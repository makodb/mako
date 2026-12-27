# Reference validation

## Core V1

The [core V1 audit](core-v1/README.md) reconciles all 142 required
behaviors, including real C calls. Its 17 competing predictions are
reported separately. The earlier full audit has a broader scope.

## Latest full audit

The [source review audit](#source-review-audit) covers 5,905
rules at `fa08d58a93`. Start with the [checkpoint](reviewed-checkpoint.md)
and [breakdown by prediction](reviewed-split.md). See the
[rule index](reviewed-rules.md) for 596 rules lacking full evidence
and the [exception review](reviewed-exceptions.md) for the first
differences without a matching alternative. The previous
[monitor audit](#monitors-and-credential-lifetimes) includes the
original run and the complete repeat of one selection.
The [progress log](../progress.md) also records focused runs.
Each audit applies only to its stated source, contract and harness.

## CRUD argument audit

At `9cd10bfa92`, [each pair](crud-arguments.md) links the pinned
declaration and the omitted and supplied histories. All 183 eligible
pairs and the separate invalid multi-update sort pair passed under
the primary model. The [report](crud-arguments.json) retains two
differences on aggregate await time and one on the form of a write
error under the independent predictions. The suite took 7.042 seconds
including MongoDB startup, after 76.086 seconds of preparation and
50.225 seconds of offline tests shared with two other selections.

## Live initial DNS discovery

The [DNS deployment replay](../interface.md#live-deployment-replay)
completed 528 client runs for contract `008a7b6a645d7dcd`, harness
`16685d54425f2976`, MongoDB Community 8.0.38 and libmongoc 2.6.1.
The [report](dns-discovery.json) records the binary digests, selected
history manifest and counts for all 24 combinations of deployment,
access control, resolver transport and client mode.

All 232 expected rejections and 296 initial client checks matched.
All 240 requested pings and 248 final host assertions passed.
The resolver handled 456 SRV queries and 432 TXT queries. Pooled
clients covered both credential examples through monitoring alone.
These are additional checks on the 67 public DNS programs. They
do not add 528 new histories to the full audit.

## Public transaction deadline and measured backoff

The [timings](transaction_limits.json) use the sources and
harness at `47209791d74d871f3899e98bd375a58e1903d993`,
contract `1becebf27a6dac3c`, MongoDB Community 8.0.38 and
libmongoc 2.6.1. The [measurement script](transaction_limits.py)
verifies the history manifest and runs an isolated replica for
each trial. All 328 checks including the replica initializations
passed. These are separate timing measurements.

The [public C API](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/doc/mongoc_client_session_with_transaction.rst#L19-L25)
specifies a 120-second retry limit. For the four long calls we
remove the short timer input and its two observations, check the
test override is zero and sleep in the first application callback
**before** the first insert. This advances the actual retry clock
without holding a server transaction open during the sleep. The
other predicates still check the calls, errors, labels and stored
documents. The observer bounds the deadline between two measured
times. It does not locate its exact transition.

| First attempt | Total duration in seconds | Invocations | Result |
|---|---:|---:|---|
| Transient callback at 118 s | 118.012787 | 2 | Retry committed |
| Transient callback at 121 s | 121.110430 | 1 | Original application error |
| Uncertain commit after 121 s | 121.110340 | 1 | Code 251 with unknown result label |
| Transient commit after 121 s | 121.110965 | 1 | Code 251 with transient label |

The separate [backoff check](../interface.md#paired-transaction-retry-delays)
uses the regular timing observer. All five pairs had 13 draws
and 14 callback invocations per call. The elapsed time differences
ranged from 2,287,757 to 2,299,383 microseconds. The open interval
from 1,800,000 to 2,800,000 microseconds comes from the driver
test. No measured value establishes an expected delay.

Copy both files to the pinned checkout and run in its reference
container. `--verify` checks the recorded data. `--measure` runs
the four long calls concurrently and emits fresh JSON.

```sh
export PYTHONPATH=spec/mongodb/8.0:tests/mongodb/contract
p=spec/mongodb/8.0/validation/transaction_limits
python3 -B "$p.py" --verify "$p.json"
python3 -B "$p.py" --measure
```

## Fixed jitter on consecutive inserts

The [ten measured pairs](backoff.json) at `2d6370acd0` exercise
[backpressure test 1](../interface.md#client-backpressure) against
MongoDB 8.0.38 with the release libmongoc 2.6.1 build. The
[observer](backoff.py) uses the private jitter hook from the pinned
[C test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-client-backpressure.c#L481-L566)
in a temporary copy of the adapter. The hook supplies zero on the
first call and one on the second. Time only the insert call with
the BSON monotonic clock. Each call must draw jitter twice. Every
pair starts a fresh private replica and checks all 32 steps including
setup, command attempts, failures, cleanup and readback.

All ten differences met the strict source bounds. The additional
duration ranged from 599,794 to 600,473 microseconds. These figures
are a timing check for this specific forced schedule. They do not
estimate latency for the default jitter distribution.

Use the harness from the experiment. Replace `--verify` and the
filename with `--measure` to repeat the ten pairs with cached inputs.

```sh
python3 - <<'CHECK_BACKOFF'
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory, TemporaryFile

here = Path("spec/mongodb/8.0/validation")
with TemporaryDirectory(dir=".") as root, TemporaryFile() as archive:
    run(["git", "archive", "2d6370acd0", "--", "scripts/test_mongodb.sh",
         "scripts/mongodb_in_container.sh", "spec/mongodb/8.0",
         "tests/mongodb/reference.json", "tests/mongodb/contract"], stdout=archive, check=True)
    archive.seek(0)
    run(["tar", "-C", root, "-xf", "-"], stdin=archive, check=True)
    run(["scripts/mongodb_container.sh", "env",
         f"PYTHONPATH={root}/spec/mongodb/8.0:{root}/tests/mongodb/contract",
         "python3", "-B", here / "backoff.py", "--verify", here / "backoff.json"], check=True)
CHECK_BACKOFF
```

## Backoff across different retry errors

The [five pairs](mixed-backoff.json) at `076f0d98e9` exercise the
[read](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/tests/README.md#L271-L319)
and [write](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/tests/README.md)
sequences that mix overload and ordinary errors. On each private
MongoDB 8.0.38 replica the initial code 91 includes the overload
label. A second client switches the failure after the first reply.
Both later attempts receive the ordinary retryable error. All five
runs passed the 36 public steps per pair.

The [observer](mixed_backoff.py) sets the application's jitter value
to one through the C test hook. At the three command starts, the
cumulative number of draws was 0, 1 and 1 for each of the ten
operations. The first gap ranged from 500,791 to 501,157 microseconds
and the second from 500,928 to 501,450. Both intervals include other
work, including server selection. Timing alone cannot distinguish the
two paths. This evidence places a draw after the overload and none
after the ordinary error. The [separate branch counts](#retry-selection-and-backoff)
check sleep and skip directly.

Use the [paired duration procedure](#fixed-jitter-on-consecutive-inserts)
with revision `076f0d98e9`, script `mixed_backoff.py` and input
`mixed-backoff.json`. For a new sample use `--measure` in place of
`--verify` and its filename.

## Retry selection and backoff

The [first run](retry-paths.json) and [repeat](retry-paths-check.json)
used the 20 C driver programs in `retry-routers`, `retry-sequences`
and `retry-members` at `58e6cd54d8`. Each execution included three
bootstrap histories. Of 179 public checks, 177 passed. A missing
error message left the C insert error code unset. A bulk write
with an earlier concern error produced no result object. The two
independent C release predictions matched in each run.

In each run the [probe](retry_paths.py) built the pinned libmongoc
archive privately with GCC coverage enabled. Across 24 reselections,
ten retries called the sleep function and 14 advanced the generator
without a sleep. Both mixed overload sequences took each path once.
All six router programs and the overloaded read with retargeting
enabled added the first server to the deprioritized list. Every
single-router retry used the fallback. A new scan can visit a filter
more than once before a single retry. These are execution counts,
not elapsed time estimates. They supplement the public event checks
and never change their verdicts.

Run the verifier against the pinned harness in the build container.
For a new measurement, replace `--verify` and its filename with
`--measure` and use the same cached dependencies as the validation
suites. The probe writes JSON to standard output.

```sh
python3 - <<'CHECK_RETRIES'
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory, TemporaryFile

here = Path("spec/mongodb/8.0/validation")
with TemporaryDirectory(dir=".") as root, TemporaryFile() as archive:
    run(["git", "archive", "58e6cd54d8", "--", "scripts/test_mongodb.sh",
         "scripts/mongodb_in_container.sh", "spec/mongodb/8.0",
         "tests/mongodb/reference.json", "tests/mongodb/contract"], stdout=archive, check=True)
    archive.seek(0)
    run(["tar", "-C", root, "-xf", "-"], stdin=archive, check=True)
    for sample in ("retry-paths.json", "retry-paths-check.json"):
        run(["scripts/mongodb_container.sh", "env",
             f"PYTHONPATH={root}/spec/mongodb/8.0:{root}/tests/mongodb/contract",
             "python3", "-B", here / "retry_paths.py", "--verify", here / sample], check=True)
CHECK_RETRIES
```

## Starting audit

The [starting audit](baseline.json) covers all 3,903 distinct symbolic
programs in specification `04eb770d7eb64168`. The manual and driver
sources supply the rules. Reports supply only the validation results.
This is historical evidence for that digest.

| Selection | Passed / scheduled | Passed / planned steps | Failures | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 3,065 / 3,212 | 36,456 / 37,074 | 147 | 471 |
| Server fault programs | 272 / 273 | 2,386 / 2,387 | 1 | 0 |
| Router fault programs | 63 / 63 | 970 / 970 | 0 | 0 |
| Discovery faults | 28 / 28 | 387 / 387 | 0 | 0 |
| Pool faults | 24 / 24 | 195 / 195 | 0 | 0 |
| Server test commands | 14 / 14 | 85 / 85 | 0 | 0 |
| Pool observer | 37 / 37 | 76 / 76 | 0 | 0 |
| Driver helpers | 67 / 67 | 769 / 769 | 0 | 0 |
| Private libmongoc programs | 526 / 579 | Per program | 53 | Unmeasured |

The first eight selections have 3,718 scheduled histories and 41,943
steps. They include 366 repeat initializations within suites and ten
additional instances of setup histories shared between suites. The
resulting 3,342 distinct histories overlap the private C driver set by
18 local programs. The C reports identify a failing program without
establishing its last successful call. Never add a failed private
program's steps to a passing total.

Of the 147 default failures, 146 are predicate violations. The C
adapter rejected a duplicate BSON key in the other case. Each affected
step has at least one open mandatory review. The rule list describes
obligations on that step. A failure does not imply every rule on the
step failed. Six of 47 separate readings of the sources matched. All
ten narrower published C examples matched. For the C-only programs,
36 failures concerned URI inputs and 17 concerned private peers.

Two harness revisions used the same complete history manifest. Commit
`8f27cfbc8` produced 33 incorporated reports. Commit `ea504807c`
produced the server fault and server test command reruns. The first
server fault attempt rejected a valid label lookup in the adapter and
blocked 79 subsequent histories. The first test-command attempt missed
an 80 ms lower bound. The successful timing rerun does not erase the
earlier failure. Each incorporated report was checked against its own
harness and the complete frozen manifest. This mixed historical audit
cannot satisfy the single-revision gate.

## Linked C interface

The [single-revision audit](linked-driver.json) covers 5,344 distinct
programs at commit `08fd5430f216d4845f295f20297e3c37777fbaa9`,
contract `58cac598b095e8f8`. All 20 server selections passed the same
2,050 offline tests and used MongoDB Community 8.0.38.
The private C selections used libmongoc 2.6.1. Counts include repeated
setup programs. A successful run of the auditor checks the accounting
and leaves failures visible.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,259 / 4,293 | 44,926 / 44,963 | 36 | 1 |
| Other 19 MongoDB suites | 1,204 / 1,209 | 12,183 / 12,190 | 5 | 2 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

Default failures included numeric and date expressions, occupied
densification bounds, chunk placement, log comments, shard draining
and a replica sync source that did not converge. The last issue left
one step unchecked. An early response in the failpoint delay test
left two subsequent steps unchecked. The four other suite failures
concerned pool observations during authentication and load balancing.
Private C differences comprised 36 URI, one socket and 17 peer cases.
Of 308 separately checked public requirements, 32 matched. All ten
narrower published examples matched. These counts overlap histories
and do not describe a percentage of the MongoDB interface.

The first default attempt ran out of container threads and produced
no report. The full repeat used the same tree and a process quota
of 4,096. Other selections used the engine's default limit. Subsequent
timing diagnostics and changes to the specification are recorded
separately in the [milestone log](../progress.md).

## Strict API and command errors

The [next audit](strict-api.json) covers 5,742 distinct programs at
commit `77f6bc47845157cd6c20946dd168ac789527c162`, contract
`9bbb15e0fec32cf9`. All 20 server selections passed the same 2,102 offline
tests. Every planned MongoDB step has a verdict.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,682 / 4,716 | 48,259 / 48,296 | 37 | 0 |
| Other 19 MongoDB suites | 1,205 / 1,209 | 12,190 / 12,194 | 4 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

MongoDB Community 8.0.38 accepted a strict `movePrimary` and moved
the database. Both the rejection and the placement postcondition
failed. Other default failures involved fractional sample sizes,
percentiles, densification, dates and identifiers, hashed chunks,
log rotation and draining. Both the replica sync and delay cases
ran to completion. The four pool failures and 54 private libmongoc
2.6.1 failures remain. Of 314 separately checked public requirements,
33 matched. All ten published C examples matched. See the report for
history names, applicable obligations and failed steps.

## Recovery and retry timeouts

The [recovery audit](recovery.json) covers 5,817 distinct programs at
commit `67a561f95ac7526c0393e611d17299d47d8202dc`, contract
`ed648c42c13993c2`. All 23 MongoDB selections passed the same 2,153
offline tests. Every scheduled MongoDB step has a verdict. The 30
private C selections report results per program.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,819 / 4,853 | 51,620 / 51,657 | 37 | 0 |
| Other 22 MongoDB suites | 1,207 / 1,212 | 12,377 / 12,382 | 5 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

Recovery after initial synchronization and after a donor failure,
as well as the retry timeout cases, completed successfully. The
default discrepancies include sample sizes, percentiles, densification,
dates and identifiers, hashed chunks, log rotation, a paused shard drain
and the strict API placement change. A 500 ms delayed ping took
499,746,954 ns. Both subsequent steps ran. The four other failures
involve pool observations during authentication or load balancing.
The private C failures cover 36 URI inputs, one socket case and 17
peer cases. Of 314 separate public checks, 33 matched. All ten
specific published examples matched. The later metadata, handshake
and named write concern cases require their own revision.

## Routed write concerns

The [routed audit](routed.json) covers 5,876 distinct programs at
commit `8357d4b5647cc1c44245260a85622656e38943b5`, contract
`0f432487997ea599`. All 23 MongoDB selections passed the same 2,177
offline tests. The other 30 selections exercise the C driver separately.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,896 / 4,932 | 52,777 / 52,824 | 39 | 8 |
| Other 22 MongoDB suites | 1,208 / 1,212 | 12,431 / 12,435 | 4 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

Two interruptions occurred in addition to the 37 default discrepancies
from the recovery audit. The secondary's sync source did not converge
within the deadline at step 12 of `voter_sync_primary`. The next status
check did not run. The new router's successful single-shard commit count
increased at step 38 of `transactions-transfer_east_commit_restart`.
Seven later checks did not run. Separate repetitions on this revision
passed all 21 and 63 steps respectively, including setup. The table
retains the original failures and the eight missed checks. None of the
routed write concern cases failed.

The other MongoDB failures concern authentication monitoring and three
pool observations on load-balanced services. Of the private C programs,
36 URI, one socket and 17 peer cases failed. Of 316 independent public
checks, 34 matched. All ten specific published examples matched.

## Independent observations

The [audit](observations.json) reconciles 5,894 histories across 53
selections at commit `098a56b716a5f0936b3455cb426bf3d06f129239`,
contract `e5ef601d0b53859a`. Each of the 23 MongoDB selections passed
2,199 offline tests. This snapshot precedes conditional field counts
and the separate chaining suite.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,914 / 4,948 | 52,989 / 53,026 | 37 | 0 |
| Other 22 MongoDB suites | 1,209 / 1,214 | 12,444 / 12,449 | 5 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

Both synchronization and router recovery passed. Every scheduled
MongoDB step had a verdict. In the monitor recovery history
`pool-recovery-hello-network-error-1`, the final failpoint counter
did not equal its starting value plus four. A separate one-case
run passed on this revision. The original observation still fails.
Authentication monitoring and three load-balanced pool observations
also failed. The private C failures cover 36 URI, one socket and 17
peer programs. Of the independent public checks, 34 of 316 matched.
All ten specific published examples matched.

## Conditional replies and recovery counters

The [audit](counters.json) reconciles 5,957 histories across 54 selections
at commit `250cf5475367ebd2bd513ccfdf7897aa83d39008`, contract
`8bde2ad6bc85cadc`. All 24 MongoDB selections passed the 2,252 offline
tests. The rounding, field path and sort extensions came later.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 4,970 / 5,012 | 53,431 / 53,476 | 45 | 0 |
| Other 23 MongoDB suites | 1,213 / 1,218 | 12,540 / 12,545 | 5 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

All 66,021 scheduled MongoDB steps have a verdict. The default failures
include numeric window types, calendar and identifier conversions,
quantiles, densification, log observations and sharding behavior.
In the chaining selection, step 29 of `voter_chaining_disabled`
observed the requested secondary despite the disabled setting.
The remaining observations ran to completion. One authentication
monitoring and three load-balanced pool programs also failed.
The private C failures span 36 URI, one socket and 17 peer programs.
Independent public obligations matched 38 of 334 times. The ten
specific published examples matched.

All four pool recovery counters started at zero. The connect timeout
and hello command error ended at two entries each. The network error
and hello timeout reached four each. The public pool-clear checks
separately observed one event at each of the three waits, zero final
events for the connect timeout and one for the command error.

Across 131 conditional field checks, 13 had no parent to inspect.
Of 138 parent documents, 39 contained the field being checked.
These were all 27 estimates in `dataSize`, ten type fields under
`aggregate.cursors[].cursor` and two
`hello.isImplicitDefaultMajorityWC` fields. An absent parent supplies
no presence evidence. No type check on a missing field establishes
its returned representation.

## Command and option evidence

The [command audit](commands.json) reconciles 6,134 distinct histories
in 54 selections at commit `3d7b03124af880c30f247c2fae0d11684ee1b698`,
contract `addf0bfd8f5595fd`. Every MongoDB selection passed the 2,294
offline tests. Whole BSON comparison, the next round of replication
source checks and the transactional joins came later.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 5,126 / 5,191 | 54,836 / 54,906 | 70 | 0 |
| Other 23 MongoDB suites | 1,214 / 1,218 | 12,541 / 12,545 | 4 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

All 67,451 MongoDB steps have a verdict. The default failures include
null array slot modification counts, rounding and window result types,
date and identifier conversions, log observations and sharding behavior.
One authentication monitoring and three load-balanced pool programs
also failed. The private C failures span 36 URI, one socket and 17
peer programs. Public requirements matched 37 of 336 independent
checks. All ten published examples matched.

The public command inventory covers 4,889 programs in 14 selections.
Discount 769 scheduled copies. Of 32,403 distinct public OP_MSG
positions, 32,350 passed. All 158 active pages have a passing
rejection case and 154 have a passing success case. All four clean
shutdown exits passed. The three Enterprise auditing pages have
only rejection evidence on Community.

| Evidence | Passing positive positions or paths | Planned positive | All paths |
|---|---:|---:|---:|
| Manual options | 455 | 456 | 461 |
| Manual arguments | 90 | 90 | 92 |
| Manual syntax | 102 | 102 | 104 |
| Alternate syntax | 5 | 5 | 5 |
| Manual results | 143 | 143 | 145 |
| Release inputs | 674 | 674 | 688 |
| Release replies | 398 | 398 | 512 |

Only `logRotate.comment` missed all of its planned positive checks.
In both file modes and with both selectors, the archive and active
file met the rotation conditions. The required marker was missing
from the new bytes. No passing position supplies positive evidence
for that option. The five options without planned successes concern
audit configuration and shutdown.

Of 22,366 C calls, 22,349 passed, with 11,033 of 11,056 required
events credited. All 767 callable public libmongoc functions have
at least one passing site, including 633 with deployment checks and
134 with local checks only. The 87 callback getters and six libbson
time functions also have passing sites. The two declaration-only
cursor hint functions have no call credit. These results establish
specific examples and leave other input and state combinations open.

## Rule and operator evidence

The [rule audit](rule-evidence.json) covers all 6,381 histories at
commit `aa7bca89cd5d92c8e799374924459eb331769074`, contract
`07fe066705a093af`. Each of the 24 Community 8.0.38 selections passed
the same 2,362 offline tests. The five-voter commit transition,
explicit rotation diagnostics and additional stored GridFS cases
came later.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 5,400 / 5,465 | 58,377 / 58,447 | 70 | 0 |
| Other 23 MongoDB suites | 1,215 / 1,220 | 12,570 / 12,575 | 5 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

All 71,022 MongoDB steps have a verdict. The default run retained
the write count, numerical, date, logging and sharding disagreements.
Other failures comprise one authentication monitoring case, three
load-balanced pool cases and a replication observation. Step 29 of
`voter_chaining_disabled` reported no source with chaining off. The
later primary-source recheck passed. That recovery leaves the earlier
failure in place. Public requirements matched 38/339 independent
checks. All ten separately checked published examples matched.

All 3,492 rules were scheduled. A passing position credits every
obligation checked there. A failing position withholds its entire
credit. A rule without a pass needs review, even when another rule
on the same step might explain the failure.

| Rule layer | All uses passed | Some uses passed | No use passed |
|---|---:|---:|---:|
| Wire | 21 | 2 | 0 |
| Server | 2,223 | 76 | 87 |
| Client | 1,028 | 26 | 29 |
| **Total** | **3,272** | **104** | **116** |

The 116 rules without a pass fall into three disjoint groups at
this checkpoint. See the [counting method](#reading-rule-and-operator-evidence)
and the `ruleEvidence.gaps` entries for missing positions.

* **84 independent public requirements** never matched. The paired
  release conditions have their own verdicts. Another eight public
  rules matched at least once. None matched at every scheduled use.
* **17 deployment rules** concern strict primary movement and its
  effects, hashed range cleanup, paused shard removal, authenticated
  checkout, null array modification counts, fractional sampling,
  log comments, unsigned identifiers, dates before 1970, directed
  rounding of infinities, occupied densification boundaries, upper
  percentiles and the classic window engine.
* **15 private libmongoc rules** concern URI parsing, the socket
  deadline, command splitting, exhaust, metadata, legacy write
  errors and GridFS. They occur in 31 of 54 failed programs. The other 23
  programs involve rules with passing evidence elsewhere. The
  [decision ledger](../reviews.json) links the paired predictions
  where the pinned driver provides a separate answer.

The public command inventory counts 5,136 programs in 14 selections
after excluding 797 extra copies. Of 34,521 raw positions, 34,467
passed. All 158 active commands have passing rejection cases and 154
have passing success cases. Positive witnesses cover 455/461 manual
options, 90/92 arguments, 102/104 syntax paths, all five alternate
forms, 674/688 declared inputs, 143/145 manual results and 400/512
declared replies. The default log comment is still the only planned
manual option without a passing positive case in this snapshot.

All 320 operator roles have a passing required C event. Of these,
319 also have a passing raw success. The remaining role is
`$vectorSearch` as an expression, with two passing rejections and
two C events on those paths. The pipeline stage has separate positive
evidence. This distinction gives no credit for managed search
ranking. The 39 entries in `operators.formsWithGaps` identify any
missing occurrence or incomplete role, including roles with other
passing positions. All 767 callable C entry points have passing
evidence, including 633 in deployment cases and 134 local-only.

## Operator constraints and conditional replies

The [operator audit](operators.json) covers all 8,182 distinct histories
at commit `26542939ad0ae5b880bc489643fbe6d5e20878fb`, contract
`88f0a31e722a8311`. Each of the 26 MongoDB Community 8.0.38 selections
passed 2,443 offline tests. Later sharded change stream, command
directory and backup histories are outside this snapshot.

| Selection | Passed / scheduled | Passed / planned steps | Failed steps | Unchecked subsequent steps |
|---|---:|---:|---:|---:|
| MongoDB default | 7,215 / 7,283 | 68,317 / 68,390 | 73 | 0 |
| Other 25 MongoDB suites | 1,221 / 1,225 | 12,698 / 12,702 | 4 | 0 |
| 30 private C selections | 626 / 680 | Per program | Unmeasured | Unmeasured |

Of 81,092 MongoDB steps, 81,015 passed and 77 failed. No step was
blocked or unconfirmed. The four failures outside the default suite
are one authentication monitoring case and three load-balanced pool
cases. The disabled-chaining observation passed on this run. See the
[preceding audit](#rule-and-operator-evidence) for the intermittent
disagreement. Public requirements matched 51/406 independent checks.
All ten published examples matched. Neither set adds steps.

| Rule layer | All uses passed | Some uses passed | No use passed |
|---|---:|---:|---:|
| Wire | 21 | 2 | 0 |
| Server | 2,388 | 75 | 90 |
| Client | 1,046 | 29 | 31 |
| **Total** | **3,455** | **106** | **121** |

All 3,682 rules were scheduled. Of the 121 with no passing use, 89
are public requirements checked separately from release expectations,
17 are deployment rules and 15 are private C rules. Look up the
uncredited positions in `ruleEvidence.gaps`. A failure on a step
carrying several obligations withholds credit for every obligation
at that step. It does not establish that all of them were violated.

The raw and C constraint pairs cover 319 of the 320 operator roles.
Both paths passed all 125 group, 201 pipeline, 12 projection, 65 query,
60 update and 131 window cases. They passed 253/255 expression cases.
For `$dateFromString`, the `zone` and `zero` cases received a successful
command where a rejection was required. See
`commandEvidence.operators.constraints.incomplete`. Every paired
role had at least one passing constraint. All its pairs passed for
318 roles. The expression use of `$vectorSearch` still has rejection
evidence only. The raw and C checks for each of the 849 pairs count
as one case here.

Positive cases passed for 456/461 manual options. The remaining five
have other evidence only. See `commandEvidence.paths` for the separate
input, success, conditional and omission counts. The 56 entries in
`commandEvidence.replyConditions` give the source, rule and positions
for 27 conditional and 29 forbidden paths. A condition can be required
at a specific position. An omitted parent can exclude multiple children.
The 64 such release fields have no independent presence credit.

## Backup diagnostics

Two preliminary runs used the direct `raw` convention for both
directions. At `dd36b0bbf3a9214e` this failed on both acquisitions
and passed on both releases. The separate write barrier history
passed. The [public router example](https://jira.mongodb.org/browse/SERVER-90566)
places the acquisition counts at `all.raw`. Both depths and member
identities remain required. Check both layout directions with
rejected examples. The shape is more specific than the manual.

The same run missed a transaction decision and a timeout during
fixture teardown. Acknowledgment can wait behind the newly acquired
lock, as the [release test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/fsync_with_prepared_transaction.js#L98-L106)
explains. Request `w: 1` on both decisions to check lock acquisition
before releasing it. Keep the independent timeout test. An abort
performed after the observation period cannot satisfy that test.

## Private calls and server verdicts

The [audit with call counts](driver-calls.json) covers all 8,698
histories at commit `74d9a0ca7dd73197599ecc98f99bedc280aa6a4c`,
contract `1793430b3e5cb7b1`. All 26 MongoDB selections passed the
2,481 offline tests. The 30 private C selections used the same
contract and adapter. The guarded call continuations, positional
updates and string boundaries were added after this run.

| Selection | Passed / scheduled | Passed / planned MongoDB steps | Failed steps | Unchecked steps |
|---|---:|---:|---:|---:|
| Community 8.0.38 default | 7,736 / 7,817 | 74,382 / 74,468 | 86 | 0 |
| Other 25 Community selections | 1,221 / 1,225 | 12,698 / 12,702 | 4 | 0 |
| 30 private libmongoc 2.6.1 selections | 626 / 680 | See call counts below | — | — |

Every MongoDB step received a verdict, with 87,080 passes and 90
failures. Of the 13 additional failed steps since the operator audit,
eight involve parsing dates. The Sunday week fields and a three-digit
year each disagreed on raw and C paths. Four steps accepted a string for
an integer backup parameter and one missed a required timeout with a prepared
transaction. The monitoring and pool failures recurred. The disabled
chaining check passed on this run. Public requirements independently
matched 53/407 checks. All ten exact published examples matched.

| Rule layer | All uses passed | Some uses passed | No use passed |
|---|---:|---:|---:|
| Wire | 25 | 2 | 0 |
| Server | 2,427 | 79 | 96 |
| Client | 1,050 | 29 | 32 |
| **Total** | **3,502** | **110** | **128** |

Every rule was scheduled. The 128 without a passing use comprise
90 independent public rules, 23 deployment rules and 15 private
C rules. Of 875 paired operator constraints, 872 passed on both
paths. The two time zone cases and the three-digit year failed on
each path. Positive evidence covers 456/461 manual options.

Of 4,537 private C calls, 4,325 matched and 44 failed. A further
113 followed a failed observation and were unchecked. Ten failed
peer conversations left 55 calls without an individual verdict.
Inspect `suites[].calls` and `suites[].failures` to distinguish an
incorrect call from an unexpected request or a missing connection
at the peer. Only successful complete programs earn rule credit.

A [later check](../progress.md#5-release-audit) at `1d773d4fd`
on the same contract verified 22 more calls after
specific postconditions. The 91 remaining calls required URI handles
that had not been constructed. All 54 program failures remained.
Keep these results separate when reproducing the archive.

## Role membership and outstanding comparisons

The [reference report](membership.json) covers
`ddb8946b9a081df48bd4a31c0a6c195235f032ca`, contract
`ffd4c209193a0728`, with 9,202 distinct histories. Each MongoDB
selection passed the 2,522 offline tests. The [comparison index](findings.md)
links every failure topic and independent prediction to the frozen
clauses and source decisions. The later bitwise, propagation and
routing histories have separate focused results.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 8,251 / 8,338 | 76,717 / 76,809 |
| 25 supplemental | 1,220 / 1,225 | 12,697 / 12,702 |
| 30 private C | 626 / 680 | — |

Every one of the 89,511 steps has a verdict. All 90 failing positions
from the [call audit](#private-calls-and-server-verdicts) failed again.
Six more failures cover empty `$indexOfCP` searches at the end of the
string or with zero width on raw and C paths. Those positions test
an inferred boundary. The seventh additional failure is the first
status read after requesting a secondary with chaining disabled.
The member reported no sync source. The later convergence check
passed. The original status remains a failed observation. Alongside
that status, the supplemental failures include one authentication
monitoring step and three load-balanced pool steps.

Of 4,537 private calls, 4,347 matched and 44 failed. Missing URI
handles prevented 91 dependent calls. A further 55 calls in ten
programs with peer mismatches have no individual verdict. No call
remained unchecked in a suffix after a failed call. Do not award
credit for the blocked or unattributed calls.

All 3,789 rules were scheduled. Of these, 3,545 passed at every site,
115 passed at some sites and 129 had no passing site. The last group
contains 91 independent interpretations, 23 deployment rules and 15
private driver rules. All ten literal examples passed. Of 420
independent public checks, 52 matched. On 13 connection status
comparisons the expanded role set matched while the direct-only set
did not. Among the 407 comparisons common to both audits, the only
change was `locks.report` at step three of `wc_pair_locks`. It
matched in the earlier run and failed here.

To regenerate the [index](#reading-the-comparison-index) at this
revision from the repository root, run

```sh
python3 tests/mongodb/contract/reference_findings.py \
  --revision ddb8946b9 spec/mongodb/8.0/validation/membership.json
```

## Replication and published driver assertions

The [audit](replication.json) covers source revision
`9784f12b36d5eaf1f31952eabfc57b602d2b9a76` and contract
`88475b20f3baa138`. The 57 selections used MongoDB 8.0.38 and
libmongoc 2.6.1. The 27 MongoDB selections each passed all 2,628
offline tests. They share some setup histories. Across all selections
there were 9,686 distinct histories. The later bucket and option
controls have [separate focused results](../progress.md).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 8,718 / 8,821 | 79,575 / 79,684 |
| 26 supplemental | 1,236 / 1,240 | 13,055 / 13,059 |
| 30 private C | 629 / 683 | — |

Every one of the 92,743 MongoDB steps has a verdict. Of the 97
failed positions in the [membership audit](#role-membership-and-outstanding-comparisons),
96 failed again. The initial status with chaining disabled passed.
The [comparison index](replication-findings.md) groups all 113
failed steps and 54 failed programs under 39 topics. These 17
additional failed steps explain the change in the MongoDB count.

* Twelve conversions of decimal text with discarded digits disagreed
  with nearest-even rounding. The independent predictions using
  truncation toward zero matched on the same replies.
* Two empty-string replacements in multibyte text disagreed with
  code point positions. Both matched insertion at byte boundaries.
* The first attempt to restart background compaction and the next
  stop both returned `ObjectIsBusy` (314). The distinct C retry
  history passed. It supplies no credit for either failed first call.
* With the balancer paused, a second shard removal reported completion
  where the clause required an ongoing drain.

Of 4,549 private calls, 4,404 matched, 44 failed, ten were interrupted
by a peer failure and 91 lacked an input URI. Each of the ten
interrupted calls has an identified position. No remaining call
lacked attribution or went unexamined after a failure.

All 3,922 rules were scheduled. Of these, 3,663 passed at every
position and 123 at some positions. The other 136 comprise 95
independent public rules, 26 deployment rules and 15 private C
rules. All ten literal examples passed. Independent public checks
matched 107 of 583 predictions from 112 rules. Of the 420 checks
shared with the membership audit, only the lock report changed.
It matched this time. In 18 comparisons the independent prediction
matched while the main step failed. Four comparisons failed both
predicates. Neither prediction can replace the other.

The [assertion evidence](#reading-published-assertion-evidence)
uses 1,597 witness histories. Of 8,705 published sites, 6,294
matched and nine differed. There were no unconfirmed modeled sites.
Of 1,058 cases with modeled assertions, 1,054 matched all such
assertions. The four differing cases concern two checkout counts
and two event sequences. Each event sequence contributes a group
and its individual differing positions. A further 571 cases have
no modeled sites.

Of the 2,400 gated sites, 1,616 are conditional, 731 cover other
versions and 53 have explicit skips. Two additional sites ignore
the result and error. For 375 conditional cases the separate controls
matched in 279 explicit API and 16 server histories. The other 80
cases have no available control. None receives credit for the gated
assertions.

From the repository root, reproduce the index and inspect one
of the two cursor counts with

```sh
file=spec/mongodb/8.0/validation/replication.json
python3 tests/mongodb/contract/reference_findings.py --revision 9784f12b3 "$file"
python3 tests/mongodb/contract/assertion_evidence.py "$file" \
  --revision 9784f12b3 --upstream 'load_balancers/cursors.json#3'
```

## Isolated option controls

The [combined audit](option-controls.json) covers source revision
`88f61e67feee15703125ec51b6c8dcdeed9ec04d` and contract
`6b02d37ac1b3c575`. The 57 selections used MongoDB 8.0.38 and
libmongoc 2.6.1. All 27 MongoDB selections passed 2,683 offline tests
each. Across all selections there were 10,192 distinct histories.
The [later focused checks](../progress.md) have separate digests.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 9,209 / 9,327 | 81,951 / 82,088 |
| 26 supplemental | 1,236 / 1,240 | 13,055 / 13,059 |
| 30 private C | 629 / 683 | — |

Every one of the 95,147 MongoDB steps has a verdict. The
[comparison index](option-findings.md) groups 141 failed steps
and 54 failed private programs under 41 topics. Of the 113 failed
MongoDB steps in the [preceding audit](#replication-and-published-driver-assertions),
111 failed again. Both first-attempt compaction checks passed here.
The 30 additional failed positions are as follows.

* Twenty exact preferred-number interval checks and four R80 checks
  at the published test tolerance disagreed with the predicates.
* Six positions came from one binary delete limit on each path.
  Instead of rejecting that request, MongoDB reported success and
  the next read found one of the two rows. The typed control then
  removed zero rows where the contract required one. Each position
  counts separately. The final read matched.

The private C program results account for 4,549 calls, of which
4,404 matched, 44 failed, ten were interrupted by a peer failure
and 91 were blocked by a missing URI. Of 6,303 modeled published
assertions, 6,294 matched. Nine differed in four cases. A further
2,400 sites are gated and two explicitly ignore the outcome.
All ten literal example checks passed. Of 615 independent public
checks, 107 matched. The 32 additional public predictions about
array sort order and preferred numbers all differed. The primary
predicate and the independent prediction each retain a verdict.

All 3,984 rules were scheduled. Of these, 3,708 passed at every
position and 135 at some positions. The 141 without a passing
witness consist of 99 independent predictions, 27 deployment rules
and 15 private C rules. The number of such rules and the number of
failed steps happen to coincide. A rule can occur on many steps.

### Option evidence and mixed outcomes

The [option table](option-coverage.md) groups 461 field-table cells
by 460 distinct command paths. Two cells describe the same
`createUser.digestPassword` field. Of the 460 paths, 455 have
a passing positive request. The two Enterprise audit options and
three clean-exit shutdown options have no successful command reply.

For 193 paths there is a same-history success and rejection differing
only at the named option. The two requests must have the same
framing and endpoint. There are 168 paths with a type contrast and
53 with a value contrast, including 28 with both. Each of the 193
has at least one passing pair. These are raw command witnesses.
A successful envelope by itself does not establish an option's
effect. The other 267 paths include unconstrained comments, dynamic
selectors and options still needing controls.

* `delete.deletes[].limit` has a passing fractional rejection and the
  failed binary attempt described above. The lookup identifies both
  missed positions of that binary pair.
* `logRotate.comment` has four credited and four uncredited positive
  attempts. Required records were absent on the four failed checks.
* The independent type-rejection inventory has 178 of 179 paths with
  a passing witness. The longer timeout spelling in `fsync` has no
  passing mistyped request. The failure to observe a reply during a
  prepared write is counted separately.
* Three failed value pairs at `aggregate.pipeline` exercised different
  `$dateFromString` expressions. Passing other pipeline pairs does not
  clear those failures.

### Interrupted resharding and repeat

The [first audit](option-interrupted.json) records 81,936 passed
steps, 139 failed and 13 unchecked in the main selection. A commit
returned code 339 at step 9 of `place_refine_replacement_interval`.
That prevented the original reply and later identity checks from
being examined, including the positive `forceRedistribution` witness.
The missing positions disqualify this audit from a complete index.

The main selection was repeated in full on the same tree. All 56
other selection records are identical. The commit and all subsequent
checks passed this time. The single-shard commit counter in
`transactions-lookup_existing` also passed on repeat, and two of the
independent lock-report checks changed to matches. Retain both
results. A later [timestamp-based check](../interface.md#redistribution-and-key-removal)
is a separate experiment.

Reproduce the indexes from the repository root and inspect a mixed
option result and a published assertion with

```sh
file=spec/mongodb/8.0/validation/option-controls.json
python3 tests/mongodb/contract/reference_findings.py --revision 88f61e67f "$file"
python3 tests/mongodb/contract/option_report.py --revision 88f61e67f "$file"
python3 tests/mongodb/contract/option_report.py --revision 88f61e67f "$file" \
  --option 'delete.deletes[].limit'
python3 tests/mongodb/contract/assertion_evidence.py "$file" \
  --revision 88f61e67f --upstream 'load_balancers/cursors.json#3'
```

The option lookup reads the archived manifest, inventory and type
refinements as data. It checks examples, every recorded uncredited
position, paired controls and totals against the audit. The original
runner and frozen suite are needed to regenerate the complete set of
successful attempts.

## Typed option evidence

The [combined audit](typed-options.json) uses specification commit
`b66d66a984801ebcaba0a0b4777ec003e839d7cf`, digest
`204855ce7ea05765`, MongoDB 8.0.38 and libmongoc 2.6.1.
The 57 selections cover 10,610 distinct histories. Each of the
27 MongoDB selections passed 2,774 offline tests. This revision
precedes the [later focused checks](../progress.md).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 9,669 / 9,815 | 86,582 / 86,917 |
| 26 supplemental | 1,235 / 1,240 | 13,054 / 13,059 |
| 30 private C | 629 / 683 | — |

All 99,976 MongoDB steps have verdicts. The
[comparison index](typed-findings.md) groups 340 failed steps
and 54 failed private programs into 50 topics. All 141 MongoDB
positions that failed in the [previous audit](#isolated-option-controls)
failed again, using the tuple of suite, history, step and command.
The 199 additional positions break down as follows.

| Additional positions | Count | Observation |
|---|---:|---|
| Preferred numbers | 164 | 160 R80 neighbors and four scaled checks |
| Diagnostics | 10 | Binary values in dbHash and validate |
| Locking and operation inventory | 8 | Binary fsync and currentOp fields |
| Reconfiguration | 8 | Accepted binary force, changed version and stale control |
| Stepdown | 6 | Accepted binary force, changed member state and rejected control |
| Log rotation | 1 | Accepted a binary comment |
| Backup | 1 | Missed the prepared transaction deadline |
| Delayed insert | 1 | 79,793,168 ns elapsed against an 80 ms minimum |

Separate the cost of a state change from the initial mismatch.
For example, accepting the malformed reconfiguration changes the
observed version. The typed control then fails with code 103.
A binary stepdown leaves the member in state 2 and the immediate
control fails with code 10107. The audit retains each later check.
The delayed insert returned the expected error, but missed the
duration requirement. This single timing observation does not
establish a general rule for delay accuracy.

All 4,083 rules were scheduled. Of these, 3,776 passed at every
position and 155 at some positions. The 152 without a passing
witness comprise 104 independent predictions, 33 deployment rules
and 15 private C rules. Of 641 independent comparisons, 116 matched.
In 18 cases the public predicate matched while the primary step
failed. All ten literal examples passed.

The private C suites matched 4,404 of 4,549 calls. Another 44 failed
directly, ten were interrupted by peer failures and 91 required a
missing URI. The modeled published assertions retained 6,294 matches
and nine differences in four cases. There are 2,400 gated and two
explicitly ignored assertions. All 279 explicit and 16 server controls
for conditional cases passed separately. Eighty conditional cases
still lack those controls.

### Comparing field types

The [option table](typed-coverage.md) accounts for 461 manual
cells across 460 distinct paths. There are 455 accepted paths,
three clean process exits and two Enterprise audit paths without
a positive result. The passing comparisons on a single history
grew from 193 paths to 373. Of these, 370 have a type contrast,
79 a value contrast and 76 both. The 16 service forwarding pairs
and two shutdown pairs are separate.

Twelve paths have no matching rejection among the 384 with a
malformed type. They are the two currentOp switches, the dbHash
collection list, four validate switches, the fsync lock and timeout,
the logRotate comment and the force flags on reconfiguration and
stepdown. The stepdown flag also has a passing value pair. A
thirteenth path, `delete.deletes[].limit`, has four matching
rejections and one failure. Retain that distinction when reviewing
a path with at least one successful pair.

Reproduce the evidence from the repository root with

```sh
file=spec/mongodb/8.0/validation/typed-options.json
python3 tests/mongodb/contract/reference_findings.py --revision b66d66a984 "$file"
python3 tests/mongodb/contract/option_report.py --revision b66d66a984 "$file"
python3 tests/mongodb/contract/option_report.py --revision b66d66a984 "$file" \
  --option 'replSetStepDown.force'
python3 tests/mongodb/contract/assertion_evidence.py "$file" --revision b66d66a984
```

## Release field declarations

The [combined audit](declared-options.json) uses specification commit
`6611347cfb031c4d05de047ba05cf58596073e17`, digest
`de8f0e5a9f38c0b7`, MongoDB 8.0.38 and libmongoc 2.6.1.
The 57 selections cover 11,409 distinct histories. All 27 MongoDB
selections passed 2,876 offline tests. The [subsequent input
controls](../progress.md) have separate digests.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 10,495 / 10,660 | 95,338 / 95,692 |
| 26 supplemental | 1,236 / 1,240 | 13,079 / 13,083 |
| 30 private C | 629 / 683 | — |

Every MongoDB step received a verdict. The [comparison index](declared-findings.md)
groups 358 failed steps and 54 private program failures into 51 topics.
Using suite, history, position and command, 339 failed steps recur
from the [typed option audit](#typed-option-evidence). The delayed
insert met its minimum in this run. Retain the earlier short interval
in the evidence.

All 19 additional failures concern the interpretation of a field.
The records below pair each primary prediction with the independent
check on the same response.

| Requests | Count | Primary prediction | Independent result |
|---|---:|---|---|
| Explicit null in six find document options, raw and C | 12 | Same result as omission | TypeMismatch as required by the manual type check |
| Null legacy query options, raw and C | 2 | Same result as omission | TypeMismatch under the generic declaration |
| Binary metadata on find | 5 | Rejection under the typed argument declaration | All three rows under the common request grammar |

The [source clauses](declared-findings.md#independent-public-requirements)
keep both interpretations visible. Among 662 comparisons, 97 passed
both predicates, 504 passed only the primary, 37 passed only the
independent check and 24 passed neither. All ten literal examples
passed. All 4,204 rules were scheduled. Of these, 3,895 passed at
every position and 157 at some positions. The 152 without a passing
witness comprise 104 independent predictions, 33 deployment rules
and 15 private C rules.

The [manual option report](declared-coverage.md) shows 455 accepted
paths and 373 with passing single-field contrasts. The release
declarations cover additional request fields. This audit predates
their separate pair report. The 4,549 private calls include 4,404
matches, 44 failures, ten peer interruptions and 91 calls blocked by
missing URI handles. Of 6,303 executable published assertion sites,
6,294 passed. There are 2,400 gated sites and two explicit ignores.
Separate controls passed for 279 explicit operations and 16 server
cases, leaving 80 conditional cases without a separate witness.

Reproduce the reports with

```sh
file=spec/mongodb/8.0/validation/declared-options.json
python3 tests/mongodb/contract/reference_findings.py --revision 6611347cfb "$file"
python3 tests/mongodb/contract/option_report.py --revision 6611347cfb "$file"
python3 tests/mongodb/contract/assertion_evidence.py --revision 6611347cfb "$file"
```

## Release input controls

The [combined audit](input-options.json) uses commit
`ce7b6bdcb922febdea6940ae1cca58759391793d`, digest
`62ddb5dc9167189d`, MongoDB 8.0.38 and libmongoc 2.6.1. The 57
selections cover 11,483 distinct histories. Each MongoDB selection
passed 2,908 offline tests. Later histories have their own digests
in the [milestone log](../progress.md).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 10,613 / 10,779 | 96,328 / 96,683 |
| 26 supplemental | 1,235 / 1,240 | 13,078 / 13,083 |
| 30 private C | 629 / 683 | — |

Every MongoDB step received a verdict. All 358 failures in the
[release field audit](#release-field-declarations) recur by suite,
history, position and command. Two more positions failed.

* Repeated client metadata in `greeting_typed_repeats` at step 3
  failed the type check. The same reply matched the independent
  repeated-metadata requirement with code 186.
* At step 29 in `voter_chaining_disabled`, the first observation
  following the replicated write still reported a secondary as
  the sync source. A later read reported the expected primary.
  An independent run of the same schedule under
  `a71d3703f3e532c5` passed all 413 steps. Keep both observations.

The [comparison index](input-findings.md) groups the 360 failed steps
and 54 private program failures into 53 topics. Of 663 independent
comparisons, 99 passed both checks, 502 only the primary, 38 only
the independent check and 24 neither. All ten literal examples passed.
All 4,220 rules were scheduled. Of these, 3,907 passed at every
position, 161 at some positions and 152 at none.

The [input report](input-coverage.md#release-input-declarations)
tracks 748 release paths. It requires rejections on 739. At least one
passed on 734 paths and all passed on 732. The 1,177 matching errors
among 1,184 occurrences include requests with multiple invalid values.
Isolating one field at a time yielded passing contrasts on 701 of 707
paths. The six outstanding paths are `hello.client` and the five
generic fields with competing predictions. All 126 combinations for
the six unrestricted fields passed. Keep the two ignored paths and
the competing `$audit` declaration separate. The manual field inventory
has 455 accepted paths and 373 passing single-field contrasts.

Of 4,549 private calls, 4,404 matched, 44 failed, ten had peer
interruptions and 91 were blocked by missing URI handles. Of 6,303
executable published assertion sites, 6,294 passed. There are 2,400
gated sites and two explicit ignores. Separate controls passed for 279
explicit operations and 16 server cases. Another 80 conditional cases
lack a separate witness.

Reproduce the reports with

```sh
file=spec/mongodb/8.0/validation/input-options.json
python3 tests/mongodb/contract/reference_findings.py --revision ce7b6bdcb9 "$file"
python3 tests/mongodb/contract/option_report.py --revision ce7b6bdcb9 "$file"
python3 tests/mongodb/contract/assertion_evidence.py --revision ce7b6bdcb9 "$file"
```

## Command arguments and encrypted fields

The [combined audit](arguments-options.json) covers
`7e5c03f0e606e907fa14aa4525effcb2f243f062` with contract digest
`5d7a344cfdf3b245`. MongoDB 8.0.38 and libmongoc 2.6.1 ran 57
selections with 11,809 distinct histories. Each MongoDB selection
passed 2,940 offline tests. The [milestone log](../progress.md)
records the separate runs for later revisions.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 10,911 / 11,109 | 98,797 / 99,216 |
| 26 supplemental | 1,235 / 1,240 | 13,078 / 13,083 |
| 30 private C | 629 / 683 | — |

All 112,299 MongoDB steps have verdicts. The [comparison index](arguments-findings.md)
groups 424 failed steps and 54 failed private programs into 56 topics.
All 360 positions in the [preceding audit](#release-input-controls)
failed again by suite, history, position and command. The other 64
positions all matched a separately specified interpretation.

* Four role revocations with an empty role or database matched the
  missing-role interpretation. The operations left membership intact.
* Fifty-six checks of encrypted fields matched the public value type
  restrictions, including the catalog checks following creation.
  The primary schema prediction allowed a wider range of BSON types.
* Four checks of a field without a BSON type matched the release
  interpretation for unindexed fields. Keep the manual requirement
  and the independent creation and catalog evidence.

Of 947 independent comparisons, both predicates matched at 142
positions, only the primary at 511, only the independent one at
262 and neither at 32. Ten of ten literal examples matched. All
4,280 rules were scheduled. Of these, 3,954 passed everywhere,
171 in part and 155 nowhere.

The [declaration audit](arguments-coverage.md#release-input-declarations)
found at least one passing rejection on 734 of 739 paths and no
rejection failures on 731. Among 1,610 occurrences with a required
command error, 1,601 passed. A request can contain several invalid
values. Single-field contrasts passed on 701 of 707 paired paths.
All 126 field and type combinations for the six unrestricted fields
passed. The manual inventory has 455 accepted paths and 373 passing
single-field contrasts.

Of 4,549 private calls, 4,404 matched, 44 failed, ten had peer
interruptions and 91 were blocked by missing URI handles. Of 6,303
executable published assertion sites, 6,294 passed. There are 2,400
gated sites and two explicit ignores. At this revision 279 conditional
cases have a passing separate local check, 16 have a server control
and 80 lack a separate witness.

Reproduce the reports with

```sh
file=spec/mongodb/8.0/validation/arguments-options.json
python3 tests/mongodb/contract/reference_findings.py --revision 7e5c03f0e6 "$file"
python3 tests/mongodb/contract/option_report.py --revision 7e5c03f0e6 "$file"
python3 tests/mongodb/contract/assertion_evidence.py --revision 7e5c03f0e6 "$file"
```

## Source review audit

The [frozen report](reviewed-options.json) at
`fa08d58a93218d309d58ebb32e6ad60bb7db3d1c` covers 23,734 histories
on MongoDB Community 8.0.38 and libmongoc 2.6.1. Contract
`467f78dd049e420d`, harness `cd578995deea985c`. Each of the three
MongoDB invocations passed 4,153 offline tests. All 29 MongoDB
and 51 private C selections have separate, verified reports.
The [time breakdown](../timing.md#december-26-parallel-audit)
records the concurrent invocations.

| Measure | Matched | Scheduled | Difference |
|---|---:|---:|---:|
| Rules at every site | 5,309 | 5,905 | 596 |
| MongoDB steps | 165,295 | 166,377 | 1,082 |
| Independent predictions | 1,361 | 2,886 | 1,525 |
| Private C programs | 4,704 | 4,950 | 246 |

The [checkpoint](reviewed-checkpoint.md) assigns 288 rules
partial evidence and 308 no passing site. The [split](reviewed-split.md)
checks for another prediction on the same reply and against the
same rule. For 294 of the 596 incomplete rules a counterpart matched
at every missed site. These comprise 120 primary and 174 independent
rules. For another 16 a counterpart matched at some misses. For 286
it matched at none. No credit is transferred.

Of the 308 rules without a passing site, 307 have a direct
or related decision in the frozen ledger. The exception is
`client.oidc_provider_both`, discussed below.

Use the [rule index](reviewed-rules.md) to locate each missed rule
and the [comparison index](reviewed-findings.md) for every topic.
Of the 646 first differences in a scheduled history, 144
had no matching alternative. The [exception review](reviewed-exceptions.md)
gives a question and follow-up for each of 49 topics. These
counts describe observations. They do not count distinct defects.
The [comparison with the previous audit](reviewed-changes.md) uses
the original history hashes to identify changes in inputs.

### Source and deployment evidence

The [driver report](reviewed-driver.md) covers all 1,038 source
groups. The frozen review has 369 groups with executable cases,
414 partial, 38 disputed and 217 on other versions, design or context.
The [assertion evidence](reviewed-assertions.json) separates
6,294 matching assertions from nine differences, 2,400 gated
and two ignored sites. The
[private program index](reviewed-private.md) compares C calls and
separate release controls. For each of the 246 failed public
programs its separate release control passed. The controls can
change the inputs or peer script. Synthetic replies provide driver
evidence only.

See the [command evidence](reviewed-commands.md), [option pairs](reviewed-coverage.md),
[strict fields](reviewed-fields.md) and [accepted requests](reviewed-accepted.md).
The three auditing commands retain separate [prerequisites](../prerequisites.md).
The [environment review](../environments.md) distinguishes the private
fixtures from upstream requirements.

### Focused checks on the same revision

In a serial repeat the SOCKS5 selection matched all 186 steps.
The driver helper selection above retains the failed forwarding
check at `socks_9_options_clear`. In the repeat of the foreground
selection four of five steps matched. The independent prediction for
`foreground_command` matched. The OIDC provider selection matched
eight of nine steps. With both private input files present, PyMongo
used the AWS category where the specification chooses Azure.
These three extra reports are outside the 80 selections above.

### Reproduction

Use the report readers in this checkout. For the private program
index set `old` to a trusted checkout of `fa08d58a93`. The original
model describes the private peer and programs.

```sh
base=spec/mongodb/8.0/validation/reviewed
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report checkpoint_report rule_report driver_evidence exception_report evidence_split
do
  python3 -B tests/mongodb/contract/"$tool".py --revision fa08d58a93 "$base-options.json"
done
python3 -B tests/mongodb/contract/reference_changes.py b1e42006ed spec/mongodb/8.0/validation/monitors-options.json fa08d58a93 "$base-options.json"
PYTHONPATH="$old/tests/mongodb/contract:$old/spec/mongodb/8.0" python3 -B -c '
import sys
sys.path.insert(0, "tests/mongodb/contract")
import reference_findings
sys.path.pop(0)
import private_profiles
private_profiles.main()
' --revision fa08d58a93 "$base-options.json"
```

## Monitors and credential lifetimes

The [audit](monitors-options.json) covers 23,542 histories at
`b1e42006ed6b76d6b2b3dcf550fc2d30a58563be`, contract `16fcd8b9706badfd`,
harness `996ed514ecbbdb62`. All 4,032 offline checks passed. The 80
selections used MongoDB Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 17,058 / 17,588 | 142,112 / 143,079 |
| 28 supplemental | 2,520 / 2,626 | 22,450 / 22,556 |
| 51 private C | 4,704 / 4,950 | Separate driver checks |

### How the repeated selection was handled

The [first run](monitors-initial.md) had 60 blocked steps after
twelve replica startup failures and one missing independent
observation. This audit repeats the entire driver helper selection
serially and keeps the other 79 reports. Both sets have identical
contract, harness, manifest and executable hashes. The first
[report](monitors-initial.json) remains available. Only the
driver helper entry differs among the 80 selections.

| Driver helpers | Passed | Different | Blocked | Secondary results |
|---|---:|---:|---:|---:|
| Original | 4,689 | 97 | 60 | 28 / 34 |
| Serial | 4,755 | 91 | 0 | 29 / 35 |

All 91 differences repeated at the same positions. Six DNS rescan
differences cleared. All 60 previously blocked steps passed. Four
replica setup rules, two proxy rules and six DNS rules gained full
credit. The router client case reached a previously unobserved
comparison. Its primary deadline rule still differed. The
[timing breakdown](../timing.md#december-26-monitor-audit) separates
the original 106 minutes and the overlapping repeat.

### Rule and source coverage

Of 5,771 rules, 5,188 passed everywhere scheduled (89.9%), 289
passed at some sites and 294 passed at none. This includes
conflicting interpretations. The [rule index](monitors-rules.md)
traces 9,237 missed occurrences across 583 distinct rules. A
single failure can affect several rules. Each incomplete rule has
a deficit in one channel at this revision.

| Channel with incomplete evidence | Some sites passed | None passed |
|---|---:|---:|
| Primary MongoDB steps | 226 | 123 |
| Independent predictions | 33 | 146 |
| Private driver programs | 30 | 25 |
| Total | 289 | 294 |

The [frozen driver review](monitors-driver.md) covers 3,857 candidate
lines in 92 documents. Of 1,038 groups, 357 have cases, 394 are
partial, 35 disputed and 35 open. Another 217 concern design, context
or other versions. Among 1,303 linked rules, 1,158 passed everywhere,
45 at some sites and 100 at none. Of the 357 groups with cases, 312
have full evidence for all their named rules. Check the [current
review](../driver-review.md) for subsequent changes.

### MongoDB differences and isolated repeats

Of 165,635 primary steps, 164,562 passed and 1,073 differed. All have
a verdict. Among 636 first differences, 493 had a matching second
prediction, 40 matched neither and 103 had no second verdict.
Those last two groups span [48 topics](monitors-checkpoint.md#topics-without-a-matching-second-prediction-on-the-first-difference).
There were 437 later differences. In all, 1,352 of 2,868 independent
predictions matched. The [findings](monitors-findings.md) preserve
the primary verdict even when an alternative matched.

The [comparison](monitors-changes.md) with `debb88f6ab` has 23,251
identical histories, 18 edited, 273 new and none removed. The new
histories had 43 differences. On unchanged histories 1,016 primary
positions and 246 private programs differed in both audits. Two
positions differed only in the previous run and three only here.
The earlier 41 unchecked positions now have verdicts.

Two separate repeats on the same revision passed all 51 lookup
steps each time. The sync source case passed 20 of 21 and then
all 21 under the same 30-second limit. The router recovery counter
case passed 24 of 25 each time. Those 191 of 194 steps give no
additional credit to the sealed audit.

### Driver, command and option evidence

The [published assertion inventory](monitors-assertions.json) records
6,294 matches, nine differences, 2,400 gated sites and two ignored.
Six differences involve load balancing and three involve discovery
and monitoring. The [private C index](monitors-private.md) checks
all 4,950 program hashes. Both programs passed in two of 248 pairs.
Only the release program passed in the other 246. Of 17,731 calls,
17,394 matched, 236 differed, ten ended at peer interruption and
91 lacked a URI handle.

All 158 [active commands](monitors-commands.md) have passing raw
rejections and required C events. Of these, 154 have raw successes,
`shutdown` has a clean exit and three Enterprise audit commands
lack success. Of 460 [option paths](monitors-coverage.md), 455 have
passing replies and three clean exits. Paired success and rejection
controls cover 380 paths, further controls cover 56 unrestricted
fields, 16 search service paths and two exits. Six lack such a pair.
See [strict fields](monitors-fields.md) and [accepted fields](monitors-accepted.md)
for Stable API v1. All 320 operator roles have a passing C event.
The expression use of `$vectorSearch` still lacks raw success.
These examples leave all commands partially specified.

### Reproduction

Regenerate from the repository root with the updated report readers.
For the private index set `old` to a trusted checkout of `b1e42006ed`
so the private programs are compiled with their original inputs.

```sh
base=spec/mongodb/8.0/validation/monitors
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report checkpoint_report rule_report driver_evidence
do
  python3 -B tests/mongodb/contract/"$tool".py --revision b1e42006ed "$base-options.json"
done
python3 -B tests/mongodb/contract/reference_changes.py debb88f6ab spec/mongodb/8.0/validation/interfaces-options.json b1e42006ed "$base-options.json"
PYTHONPATH="$old/tests/mongodb/contract:$old/spec/mongodb/8.0" python3 -B -c '
import sys
sys.path.insert(0, "tests/mongodb/contract")
import reference_findings
sys.path.pop(0)
import private_profiles
private_profiles.main()
' --revision b1e42006ed "$base-options.json"
```

## Interface and driver review

The [audit](interfaces-options.json) covers 23,269 distinct histories
at `debb88f6abdae3810bc6d36f8435c3e3475878da`, contract `76eb7ac365e8e0f3`,
harness `9160ba711fc230cd`. The 80 selections used MongoDB Community
8.0.38 and libmongoc 2.6.1. All 3,937 offline checks passed.
The [MongoDB invocation took 97 minutes 28 seconds](../timing.md#december-26-interface-and-driver-review-audit).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 17,054 / 17,584 | 141,949 / 142,956 |
| 28 supplemental | 2,235 / 2,299 | 20,755 / 20,819 |
| 51 private C | 4,704 / 4,950 | Separate driver checks |

### Rules and driver scope

The [checkpoint](interfaces-checkpoint.md) counts each rule once,
including alternative predictions. Of 5,474 scheduled rules, 4,920
passed at every site (89.9%), 305 at some and 249 at none. That
measures the current rule set. The full API has no known denominator.
The [rule index](interfaces-rules.md) traces 9,330 missed occurrences.
A step may count against several rules. Each of the 554 affected rules
lacks credit in exactly one channel at this revision.

| Channel with incomplete evidence | Some sites passed | None passed |
|---|---:|---:|
| Primary MongoDB steps | 242 | 80 |
| Independent predictions on the same observations | 33 | 144 |
| Private driver programs | 30 | 25 |
| Total | 305 | 249 |

The [driver evidence](interfaces-driver.md) accounts for 3,857 flagged
lines in 92 documents. The 1,038 entries at this revision include 332
with cases, 380 partial, 74 open, 35 disputes and 217 concerning
design, other versions or context. The 1,057 linked rules include
954 with full evidence, 45 with partial evidence and 58 with none.
Even when all linked rules pass, a partial entry still has untested
requirements. Later reviews appear in the [current ledger](../driver-review.md).

### MongoDB observations

Of 163,775 scheduled steps, 162,704 matched, 1,030 differed and 41
received no verdict. Setup and overlapping selections count separately.
Of 594 first differences, 471 had a matching second prediction, 40
matched neither and 83 had no second verdict. Those last two groups
span [42 topics](interfaces-checkpoint.md#topics-without-a-matching-second-prediction-on-the-first-difference).
Another 436 steps differed later in the same histories. Of 2,808
independent predictions, 1,328 matched. Some explicitly check a
competing interpretation. A match leaves the original difference in
the [comparison index](interfaces-findings.md).

The [comparison with the previous audit](interfaces-changes.md)
identifies 21,941 histories with unchanged digests, 310 edited,
1,018 added and none removed. On identical histories, 962 MongoDB
positions and 209 private programs differed in both audits. Two
MongoDB positions differed only in the earlier audit. Three differed
only in the later audit. New histories account for 65 MongoDB
differences and 37 private program differences.

At step 74 of `partition_drain_left_indexed_cleanup` the cleanup
request hit the 120 second limit. The 41 positions from 75 through
115 remain unchecked in the sealed audit. The other two differences
on unchanged histories involved the single-shard commit counter and
a delay just below the 80 ms lower bound. Separate repeats on the
same revision passed all 920 steps including the unchecked tail.
These results receive no credit in the original audit.

| Repeated selection | Steps passed | Raw report SHA-256 |
|---|---:|---|
| `partition-drain` | 708 / 708 | `62ddc076a157334bbd97e459986ff9ee80ad41fa09667e70d5c3a03774e8dd5e` |
| `router-recovery` | 98 / 98 | `dd84c978334f42973e23bc706622dc31a6f67e9a532d8e1568355d9144c7bf1a` |
| `failpoints` | 114 / 114 | `fe54843258c9afec1585b79e3d212ec32c423786ef1d0d907601ef3429e354f1` |

### Public and private driver checks

The [published assertion file](interfaces-assertions.json) accounts
for 6,294 matches, nine differences, 2,400 gated sites and two ignored
sites. Six differences concern load balancing and three concern
discovery and monitoring.

The [private comparison index](interfaces-private.md) verifies all
4,950 program digests. Among 248 paired programs both passed in two
pairs and only the release program passed in 246. That accounts for
every private program failure. Some controls change the peer response
or time unit. Of 17,731 calls, 17,394 matched, 236 differed, ten were
interrupted by a peer and 91 lacked a URI handle.

### Commands and options

All 158 [active commands](interfaces-commands.md) have passing C events
and raw rejections. There are 154 raw successes, a clean exit for
`shutdown` and three Enterprise audit commands with no success.
Of 460 [option paths](interfaces-coverage.md), 455 have passing replies
and three have clean exits. Isolated success and rejection pairs cover
380. Additional controls cover 56 unrestricted types, 16 search
service paths and two exits. Six remain outside those categories.
The [strict](interfaces-fields.md) and [accepted](interfaces-accepted.md)
tables cover Stable API v1. All 320 operator roles have a passing
C event. The expression use of `$vectorSearch` is the one role
without a raw success. No command is certified complete.

### Reproduction

Keep the exported history in `histories/` alongside the audit.
The rule reader checks its SHA-256 digest against the manifest
before accounting for each interrupted position.

Regenerate from the repository root with the updated report readers.
For the private index set `old` to a trusted checkout of `debb88f6ab`
so the private programs are compiled with their original inputs.

```sh
base=spec/mongodb/8.0/validation/interfaces
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report checkpoint_report rule_report driver_evidence
do
  python3 -B tests/mongodb/contract/"$tool".py --revision debb88f6ab "$base-options.json"
done
python3 -B tests/mongodb/contract/reference_changes.py 076f0d98e9 spec/mongodb/8.0/validation/bindings-options.json debb88f6ab "$base-options.json"
PYTHONPATH="$old/tests/mongodb/contract:$old/spec/mongodb/8.0" python3 -B -c '
import sys
sys.path.insert(0, "tests/mongodb/contract")
import reference_findings
sys.path.pop(0)
import private_profiles
private_profiles.main()
' --revision debb88f6ab "$base-options.json"
```

## CRUD arguments and option controls

The [audit](bindings-options.json) covers 22,251 distinct histories
at `076f0d98e934e6f9abfeab14338e0fcf4d8f257d`, contract `a0a3ee8a6e584625`,
harness `1b392724c8c76953`. The 74 selections used MongoDB Community
8.0.38 and libmongoc 2.6.1. All 3,848 offline checks passed.
The [invocation took 97 minutes 36 seconds](../timing.md#december-26-argument-and-option-audit).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 16,559 / 17,031 | 139,279 / 140,185 |
| 28 supplemental | 2,199 / 2,257 | 20,459 / 20,517 |
| 45 private C | 4,298 / 4,507 | Separate driver checks |

Repeated setup and selection overlap count separately. All 160,702
MongoDB steps received verdicts. There were 159,738 matches and
964 differences. One private replica failed to stop cleanly after
`topology_force_omitted`. This deployment failure has no command,
step or rule and remains in the [comparison index](bindings-findings.md).
On the frozen revision, the isolated rerun reproduced the shutdown
failure after all 16 steps matched. Three later runs waiting for
primary readiness after unfreeze passed all 16 steps and stopped
cleanly. The later readiness check receives no contract credit.
With this barrier, contract `b848fd391499075d` passed all 64
steps of the separate secondary reconfiguration suite. Its eight
histories include setup, both term variants and both transports.
The report replayed and all 3,889 offline checks passed.

Of 530 first differences, 408 had a matching second prediction,
40 matched neither and 82 had no second verdict. The latter two
categories cover [41 topics](bindings-checkpoint.md#topics-without-a-matching-second-prediction-on-the-first-difference).
Another 434 steps differed later in the same histories. A second
match cannot erase a primary difference. The two predictions can
check different properties of the same reply.

All 5,324 rules were exercised. The [rule index](bindings-rules.md)
reconciles 8,906 missed rule occurrences. A single failed step can
withhold credit from several rules. Exactly 4,809 rules passed at
all their sites. Each remaining rule lacks credit in one channel.

| Channel with differences | Some sites passed | None passed |
|---|---:|---:|
| Primary MongoDB steps | 224 | 71 |
| Independent predictions on the same observations | 33 | 140 |
| Private driver programs | 28 | 19 |
| Total | 285 | 230 |

Of 2,735 independent predictions, 1,263 matched. They include
intentionally competing readings of the sources. Of the 6,303
[published assertion sites](bindings-assertions.json) with verdicts,
6,294 matched. Six differences concern load balancers and three
concern discovery and monitoring. Another 2,400 sites were gated
and two ignored. See the gate categories in the previous audit.

The [private index](bindings-private.md) checks the hashes of all
4,507 programs. Of 211 pairs both programs passed in two and only
the release program passed in 209. This accounts for every failed
private program, including those where the peer expected a different
request. Some controls change a peer script or time unit. Of 12,766
calls, 12,466 matched, 199 differed, ten were interrupted by a peer
and 91 lacked a URI handle following a constructor failure.

The [command audit](bindings-commands.md) has raw rejection evidence
and a passing required C event for all 158 active names. There are
154 successful commands, a clean exit for `shutdown` and three
Enterprise audit commands with no success. Of 460 [option paths](bindings-coverage.md),
455 have passing replies and three have clean exits. Standard success
and rejection pairs now cover 380 paths, up from 373. Alternative
controls cover 74 more, including 56 unrestricted types, 16 search
service paths and two exits. Six remain outside those categories.
See the [strict](bindings-fields.md) and [accepted](bindings-accepted.md)
field tables for Stable API v1. All 320 operator roles have C events,
319 have raw successes and the expression use of `$vectorSearch`
still lacks raw success. No command is certified complete.

The [comparison with the previous audit](bindings-changes.md)
shows 835 added histories, 1,614 edited and none removed. The two runs
share 914 failed MongoDB positions and 204 failed C programs on
identical histories. Only the later audit has a busy compaction and
a disabled-chaining difference at two further positions on identical
histories. Edited histories have 40 MongoDB and three C differences
in each run. New histories account for eight MongoDB differences and
two C differences.

Regenerate from the repository root with the updated report readers.
For the private index set `old` to a trusted checkout of `076f0d98e9`
so the private programs are compiled with their original inputs.

```sh
base=spec/mongodb/8.0/validation/bindings
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report checkpoint_report rule_report
do
  python3 -B tests/mongodb/contract/"$tool".py --revision 076f0d98e9 "$base-options.json"
done
python3 -B tests/mongodb/contract/reference_changes.py 7d8cd2afcc spec/mongodb/8.0/validation/discovery-options.json 076f0d98e9 "$base-options.json"
PYTHONPATH="$old/tests/mongodb/contract:$old/spec/mongodb/8.0" python3 -B -c '
import sys
sys.path.insert(0, "tests/mongodb/contract")
import reference_findings
sys.path.pop(0)
import private_profiles
private_profiles.main()
' --revision 076f0d98e9 "$base-options.json"
```

## Discovery and driver programs

The [audit](discovery-options.json) covers 21,416 distinct histories
at `7d8cd2afcc647802406dd3125ead0b2132ba2538`, contract `7cfbc08ddc90d437`,
harness `8d53705c02845f82`. The 72 selections used MongoDB Community
8.0.38 and libmongoc 2.6.1. All 3,733 offline checks passed. The
[invocation took 93 minutes 53 seconds](../timing.md#december-26-full-run).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,760 / 16,226 | 134,400 / 135,298 |
| 26 supplemental | 2,181 / 2,237 | 20,188 / 20,244 |
| 45 private C | 4,275 / 4,482 | Separate driver checks |

Setup and repeated histories can contribute to several selections.
All 155,542 MongoDB steps received verdicts. There were 154,588
matches and 954 differences. The [comparison index](discovery-findings.md)
accounts for every difference. The first difference in each of
522 histories is tabulated in the [checkpoint](discovery-checkpoint.md).
On 390 of those steps a second prediction matched. For 40 neither
matched and 92 had no second verdict. The latter two categories
cover 43 topics. Another 432 differences occurred later in those
histories. A second match cannot erase a conflict or identify its cause.

Of 5,197 scheduled rules, 4,700 matched at every site, 276 at some
sites and 221 at none. The table counts rules by the channel where
they lack credit. No rule had a deficit in more than one channel
on this revision. Several rules can depend on the same failed call.

| Channel with differences | Some sites passed | None passed |
|---|---:|---:|
| Primary MongoDB steps | 218 | 69 |
| Independent predictions on the same observations | 30 | 133 |
| Private driver programs | 28 | 19 |
| Total | 276 | 221 |

The [rule index](discovery-rules.md) links each of the 497 rules to a
missed location and any decision in the ledger. Of the 221 without a
passing site, 155 have a direct decision, 34 are mentioned in another
decision and 32 have neither link. The 8,831 missed rule checks share
observations. They are counted independently of the number of failed
steps, predictions and programs.

All 2,662 independent predictions received a verdict. Only 1,233
matched. These include competing interpretations, so there is no
single expected pass rate. Of 6,303 [published assertion sites](discovery-assertions.json)
with verdicts, 6,294 matched. The nine differences concern load
balancers (six) and discovery and monitoring (three). Another
2,400 sites were gated and two ignored. The gated sites need other
versions (731), follow an explicit skip (53) or depend on unavailable
features (1,616). Control cases have their own results.

Of the 12,735 private C calls, 12,437 matched, 197 differed, ten
were interrupted at the peer and 91 required a missing URI handle.
The [private index](discovery-private.md) verifies 197 pairs of
programs against the manifest. Both passed in two pairs and only
the release-specific program passed in 195. Twelve failed programs
have no pair on this revision.

The [command results](discovery-commands.md) include raw rejection
and a required C event for all 158 active names. There are 154
commands with a successful reply and a verified exit for `shutdown`.
The three auditing commands still lack a successful reply.
The [option results](discovery-coverage.md) cover 460 paths.
Of these 455 have a successful reply, three have a clean exit
and two need Enterprise auditing. See the [strict fields](discovery-fields.md)
and [stable fields](discovery-accepted.md) for API version one.
The C driver has a passing event for all 320 operator roles.
There is raw success for 319. The expression use of `$vectorSearch`
has no raw success. These are individual examples. Every command
remains partial.

The [comparison with the previous audit](discovery-changes.md)
shows 1,838 added histories, 55 edited and none removed. The two
runs share 899 failed MongoDB positions and 61 failed C programs
on identical histories. Eight earlier differences on identical
histories did not recur. The edited histories have 13 differences
in each run. New histories account for 42 MongoDB differences and
146 C differences. These counts describe observations on two
different versions of the test harness.

To check the indexes from the repository root, run

```sh
base=spec/mongodb/8.0/validation/discovery
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles checkpoint_report rule_report
do
  python3 tests/mongodb/contract/"$tool".py --revision 7d8cd2afcc "$base-options.json"
done
python3 tests/mongodb/contract/reference_changes.py 6699c1660c spec/mongodb/8.0/validation/prose-options.json 7d8cd2afcc "$base-options.json"
```

## Driver prose and DNS deployments

The [audit](prose-options.json) covers 19,578 histories at
`6699c1660ca3986d2f4f16c2c2b324f60ff4bcf9`, contract `0cebd0a0765fda8b`.
The 72 selections used MongoDB Community 8.0.38 and libmongoc 2.6.1.
All 3,571 offline checks passed. See the [timing breakdown](../timing.md#a-complete-mongodb-batch).

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,366 / 15,805 | 130,457 / 131,373 |
| 26 supplemental | 1,928 / 1,977 | 19,388 / 19,437 |
| 45 private C | 3,239 / 3,300 | Separate driver checks |

MongoDB matched 149,845 of 150,810 steps. The [index](prose-findings.md)
accounts for 920 failures across 488 scheduled histories. A second
prediction matched on 730, neither matched on 57 and 133 lacked
a second verdict. Of all failures, 432 followed an earlier failure
in the same history. Of 4,964 rules, 4,488 matched everywhere,
283 at some sites and 193 at none. No rule was unscheduled.

Three histories stopped before the end. The router lock response
lacked client information. A recovery counter missed its expected
increment. Range cleanup timed out on a donor. Those interruptions
left 1, 3 and 41 unchecked positions respectively. Withhold them
from every coverage calculation. The [isolated repeats](prose-reruns.json)
also include two transaction histories that continued after a
counter difference. All 246 primary steps including setup passed
on repeat. The separate `locks.router` prediction still differed.

Of 2,363 planned independent comparisons, 2,361 had verdicts.
In addition to the router lock result the Node observer could
not check abort suppression after a timeout. The
[three repeats](prose-timeouts.json) with the same frozen offline
gate took 153,261, 153,031 and 155,482 microseconds for the operation.
Each exceeded 150,000 and failed the suppression check. No repeat
changes a verdict or count in the main audit.

The [C comparisons](prose-private.md) account for 51 failed calls,
10 peer interruptions and 91 calls blocked by missing URI handles.
The [command report](prose-commands.md) records required C events
and raw rejection evidence for all 158 active commands, with raw
success for 154. See the [manual option paths](prose-coverage.md),
[strict fields](prose-fields.md) and [accepted fields](prose-accepted.md).
Of 6,303 [assertion sites](prose-assertions.json) with verdicts,
6,294 matched and nine differed. Another 2,400 were gated and two
ignored. These counts describe this revision only.

To reconstruct the original reference summary, remove only
`uncheckedPositions` and `uncheckedComparisons` from the selections,
serialize with sorted keys and two spaces of indentation, then append
a newline. The original SHA-256 was
`4882024acc032ea56aee5b43c58ef6e36799d32450b83f0f658bec0a44ab8fc1`.
Those arrays were computed from the schedules at the frozen
revision. Replaying the schedule without crediting any failed or
unchecked position reproduced the complete command evidence.

```sh
base=spec/mongodb/8.0/validation/prose
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 6699c1660c "$base-options.json"
done
python3 tests/mongodb/contract/reference_repeats.py --revision 6699c1660c "$base-options.json" "$base-reruns.json"
```

## Handshake and server monitoring

The [audit](monitoring-options.json) covers 19,403 histories at
`3707dd93257c2bb823e6c63af06f21a3f4e32e86`, contract `21f5cc6c5c5f977e`.
The 72 selections used MongoDB Community 8.0.38 and libmongoc 2.6.1.
All 3,501 offline checks passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,371 / 15,805 | 130,507 / 131,373 |
| 26 supplemental | 1,688 / 1,696 | 17,506 / 17,514 |
| 45 private C | 3,239 / 3,300 | Separate driver checks |

MongoDB passed 148,013 of 148,887 steps. Of the 874 differences
in the [comparison index](monitoring-findings.md), 723 matched
a second predicate, 52 matched neither and 99 had one prediction.
In 432 cases a previous step in the same history had already failed.
Of 4,875 scheduled rules, 4,443 passed everywhere, 254 at some sites
and 178 at none.

The [first pass](monitoring-initial.json) records 147,989 matched,
875 failed and 23 unchecked steps. A replica did not converge on
the required upstream member within 30 seconds. The separate
`sync-chaining` selection on the same revision passed 503 of 503
steps. It supplies the latest result used in the audit. The other
71 selections are identical in both reports.

Compared with the [DNS audit](#dns-discovery-and-polling),
the C driver omitted agent metadata in 27 cases and missed one
function environment. Each result matched the separate C release
prediction. The Python observer differed on a mixed provider
case. The pool recovery count also differed. The earlier lookup
counter and disabled-chaining differences did not recur.
The [private C report](monitoring-private.md) records 51 failed
calls, 10 interrupted by peer checks and 91 blocked by missing
URI handles. Its verdicts are separate from the live step counts.

The [command report](monitoring-commands.md) records required C
events and rejection evidence for all 158 active commands and
raw success for 154. See the [manual options](monitoring-coverage.md),
[strict fields](monitoring-fields.md) and [accepted fields](monitoring-accepted.md).
Of 6,302 [assertion sites](monitoring-assertions.json) with verdicts,
6,293 matched and nine differed. One recovery assertion remains
unconfirmed, 2,400 gated and two ignored.

The main run took 2,412 seconds after 66 seconds of preparation
and 127 seconds of offline tests. The 23 sharding groups that each
took at least five minutes accounted for 10,127 of 15,978 combined
deployment seconds across 1,224 groups. These durations overlap.

```sh
file=spec/mongodb/8.0/validation/monitoring-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 3707dd9325 "$file"
done
```

## DNS discovery and polling

The [audit](seedlist-options.json) covers 19,262 histories at
`4d3c8b7c041a4032632c15289611b4cc28671beb`, contract `008a7b6a645d7dcd`.
All 3,473 offline tests passed. The 71 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,354 / 15,761 | 130,490 / 131,329 |
| 26 supplemental | 1,595 / 1,602 | 17,346 / 17,353 |
| 44 private C | 3,233 / 3,294 | Separate driver checks |

All 148,682 MongoDB steps had a verdict. Of the 846 differences in
the [comparison index](seedlist-findings.md), 695 matched a second
prediction, 52 matched neither and 99 had one prediction. A previous
step had failed in 432 cases. Of 4,850 rules, 4,418 passed everywhere,
257 at some sites and 175 at none.

Two positions that passed in the [earlier audit](#uri-diagnostics-and-command-logging)
differed here. One lookup transaction reported a single-shard
commit initiation. One replica member did not report the primary
as its sync source while chaining was disabled. Both prepared
transaction fsync waits still exceeded their deadlines.

Of 200 additional private C programs, 198 passed. Two URI-only
conflicts with a positive SRV host limit were rejected before
either DNS lookup. The public ordering rule requires resolution
first. Keep the [private program evidence](seedlist-private.md)
separate from the [528 live DNS runs](#live-initial-dns-discovery).
The live runs cover the same contract and harness. They have their
own report and are excluded from the step counts above.

The [command report](seedlist-commands.md) records passing required
C events for all 158 active commands and raw successes for 154.
See the [manual options](seedlist-coverage.md), [strict fields](seedlist-fields.md)
and [successful fields](seedlist-accepted.md). Of the 6,303
[assertion sites](seedlist-assertions.json) with a verdict, 6,294
matched and nine differed. Another 2,400 sites were gated and two
ignored.

```sh
file=spec/mongodb/8.0/validation/seedlist-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 4d3c8b7c04 "$file"
done
```

## URI diagnostics and command logging

The [audit](diagnostics-options.json) covers 19,062 histories at
`8eb51f6c722809d75a44919f528d67f7a4259a49`, contract `09d9100706ce2669`.
All 3,451 offline tests passed. The 65 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,355 / 15,761 | 130,491 / 131,329 |
| 26 supplemental | 1,596 / 1,602 | 17,347 / 17,353 |
| 38 private C | 3,035 / 3,094 | Separate driver checks |

All 148,682 MongoDB steps had a verdict. Of the 844 differences in
the [comparison index](diagnostics-findings.md), 695 matched a second
prediction, 52 matched neither and 97 had one prediction. A previous
step had already failed in 432 cases. Of 4,835 rules, 4,408 passed
everywhere, 252 at some sites and 175 at none.

The router recovery counter and sync source checks that differed
in the [preceding audit](#bson-corpus-and-storage) passed here. Both
prepared transaction fsync waits exceeded the deadline again.
All new URI and logging histories passed. The
[private driver report](diagnostics-private.md) records the same
59 failing programs and tracks continuations after failed calls.

The [command report](diagnostics-commands.md) records passing required
C events for all 158 active commands and raw successes for 154.
See the [manual options](diagnostics-coverage.md), [strict fields](diagnostics-fields.md)
and [successful fields](diagnostics-accepted.md) for their individual
denominators. Of 6,303 [assertion sites](diagnostics-assertions.json)
with a verdict, 6,294 matched and nine differed. Another 2,400
sites were gated and two ignored.

```sh
file=spec/mongodb/8.0/validation/diagnostics-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 8eb51f6c72 "$file"
done
```

## BSON corpus and storage

The [audit](corpus-options.json) covers 18,877 histories at
`7d2ad5d45bdae0898abb3cf3ac3e55d8c9284a3d`, contract `5c71b0e2211ba7da`.
All 3,432 offline tests passed. The 61 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,350 / 15,757 | 127,314 / 128,153 |
| 26 supplemental | 1,592 / 1,599 | 17,343 / 17,350 |
| 34 private C | 2,857 / 2,916 | Separate driver checks |

All 145,503 MongoDB steps had a verdict. Of the 846 differences in
the [comparison index](corpus-findings.md), 695 matched a second
prediction, 52 matched neither and 99 had one prediction. An earlier
step had already failed in 432 cases. Of 4,816 rules, 4,385 passed
everywhere, 256 at some sites and 175 at none.

Two steps that passed in the [previous audit](#transaction-and-gridfs-prose)
differed here. One router reported a different single-shard commit
counter during recovery. One replica set member had no sync source
at the observation with chaining disabled. Both prepared transaction
fsync waits exceeded the deadline again.

All the new MongoDB vector and corpus storage checks passed.
The [private driver report](corpus-private.md) lists 59 differences.
The five new ones cover two JavaScript string inputs with embedded
NUL, two quoted double spellings and a numeric date at the top level.
All five are among the C release's excluded corpus cases. Keep their
public expectations separate from the storage results.

The [command report](corpus-commands.md) records passing required
C events for all 158 active commands and raw successes for 154.
See the [manual options](corpus-coverage.md), [strict fields](corpus-fields.md)
and [successful fields](corpus-accepted.md) for their individual
denominators. Of 6,303 [assertion sites](corpus-assertions.json)
with a verdict, 6,294 matched and nine differed. Another 2,400
sites were gated and two ignored.

```sh
file=spec/mongodb/8.0/validation/corpus-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 7d2ad5d45b "$file"
done
```

## Transaction and GridFS prose

The [audit](transactions-options.json) covers 16,628 histories at
`d5a4cd660bb91234fa86fc502b77eb84a9e900a8`, contract `a7e8f29e1aa64af9`.
All 3,409 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,285 / 15,691 | 127,137 / 127,975 |
| 26 supplemental | 1,591 / 1,597 | 17,339 / 17,345 |
| 31 private C | 680 / 734 | Separate peer |

Every scheduled MongoDB step had a verdict. The [comparison index](transactions-findings.md)
counts 144,476 of 145,320 steps passed and 844 failed. A second
prediction matched on 695 failures. Neither matched on 52. The
remaining 97 had one prediction. An earlier step had failed in
432 cases. Of 4,793 rules, 4,368 passed everywhere, 250 at some
sites and 175 at none.

Compared with [session method coverage](#session-method-coverage),
two differences disappeared in this run. The second router recovery
counter and the delayed insert duration both passed. Keep their
earlier results as evidence of run-to-run variation. Both prepared
transaction fsync waits again exceeded the observation deadline.
The new transaction, callback and GridFS histories all passed.
The [long callback measurements](#public-transaction-deadline-and-measured-backoff)
are separate from these totals.

The [command report](transactions-commands.md) records passing required
C events for all 158 active commands, with 154 passing raw successes.
The [manual options](transactions-coverage.md), [strict fields](transactions-fields.md)
and [successful fields](transactions-accepted.md) use distinct denominators.
Of 6,303 modeled [assertion sites](transactions-assertions.json), 6,294
matched and nine differed. Another 2,400 sites were gated and two
ignored. The [private C report](transactions-private.md) accounts for
54 failed programs.

```sh
file=spec/mongodb/8.0/validation/transactions-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision d5a4cd660b "$file"
done
```

## Session method coverage

The [audit](methods-options.json) covers 16,615 histories at
`b9506ce05bc3c33290f03ec37e4c6f8e6faf92a0`, contract `14f8133467dcfe12`.
All 3,390 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,279 / 15,686 | 126,621 / 127,460 |
| 26 supplemental | 1,578 / 1,585 | 17,226 / 17,233 |
| 31 private C | 680 / 734 | Separate peer |

Every scheduled MongoDB step had a verdict. The [comparison index](methods-findings.md)
counts 143,847 of 144,693 steps passed and 846 failed. A second
prediction matched on 695 failures. Neither matched on 52. The
remaining 99 had one prediction. An earlier step had already failed
in 432 cases. Of the 4,779 rules, 4,351 passed everywhere, 253 at
some sites and 175 at none.

The [previous run](#session-reuse-and-clock-propagation) had three
fewer differences. On a client missing a logical session timeout
or advertising a null timeout, session creation returned an error
immediately. This matched the independent C prediction in each
case. The recovery test on the second router observed an unexpected
increase in the single-shard commit counter. The delayed insert took
79,875,939 ns against an 80 ms minimum. Both prepared transaction
fsync waits expired again, including in a separate replay.

The [command report](methods-commands.md) records passing required
C events for all 158 active commands. The [manual options](methods-coverage.md),
[strict fields](methods-fields.md) and [successful fields](methods-accepted.md)
use distinct denominators. Of 6,303 modeled [assertion sites](methods-assertions.json),
6,294 matched and nine differed. Another 2,400 sites were gated and
two ignored. The [private C report](methods-private.md) accounts
for 54 failed programs.

```sh
file=spec/mongodb/8.0/validation/methods-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision b9506ce05b "$file"
done
```

## Session reuse and clock propagation

The [audit](sessions-options.json) covers 16,561 histories at
`3c90d0cda3ef91d963137a70a98225fa1e9f549b`, contract `c76db21c48b16fc7`.
All 3,367 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,228 / 15,632 | 125,818 / 126,654 |
| 26 supplemental | 1,578 / 1,585 | 17,226 / 17,233 |
| 31 private C | 680 / 734 | Separate peer |

Every scheduled MongoDB step had a verdict. The [comparison index](sessions-findings.md)
counts 143,044 of 143,887 steps passed and 843 failed. A second
prediction matched on 693 failures. Neither matched on 52. The
remaining 98 had one prediction. In 432 cases an earlier step in
the same history had already failed. Of the 4,756 rules, 4,330
passed everywhere, 252 at some sites and 174 at none.

Compared with the [retry run](#retry-selection-and-pool-events),
six unused UUID comparisons differed and matched independent C
predictions. The first pooled ping omitted the cluster clock as
predicted by the C release. The public gossip prediction differed.
The delayed ping cleared the minimum this time. The delayed insert
took 79,819,314 ns against an 80 ms minimum. Both ten-second
prepared transaction fsync waits expired.

The [command report](sessions-commands.md) records passing required
C events for all 158 active commands. The [manual options](sessions-coverage.md),
[strict fields](sessions-fields.md) and [successful fields](sessions-accepted.md)
use distinct denominators. Of 6,303 modeled [assertion sites](sessions-assertions.json),
6,294 matched and nine differed. Another 2,400 sites were gated and
two ignored. The [private C report](sessions-private.md) accounts
for 54 failed programs.

```sh
file=spec/mongodb/8.0/validation/sessions-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 3c90d0cda3 "$file"
done
```

## Retry selection and pool events

The [audit](retries-options.json) covers 16,515 histories at
`2d6370acd0461749019bf7b212a6186ac49acce5`, contract `56728d67f88d8311`.
All 3,349 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,186 / 15,586 | 124,836 / 125,666 |
| 26 supplemental | 1,578 / 1,585 | 17,225 / 17,233 |
| 31 private C | 680 / 734 | Separate peer |

MongoDB passed 142,061 of 142,899 steps. Every scheduled step
had a verdict. Of 4,736 rules, 4,313 passed everywhere, 249 passed
at some sites and 174 passed nowhere. The [comparison index](retries-findings.md)
accounts for 838 failed steps. A second prediction matched on
687, neither matched on 52 and 99 had one prediction. Of those
failures, 431 followed an earlier failure in the same history.

Compared with the [change stream run](#numbered-change-stream-scenarios),
the primary sync-source check passed. Both ten-second fsync waits
on prepared transactions expired. Two delay checks ran short. The
ping reply at step 3 took 499,931,089 ns against a 500 ms minimum.
The insert at step 5 took 79,860,838 ns against 80 ms. These remain
failed comparisons. Two new retryable write comparisons differed
on the original error and on bulk results after a concern error.
Both matched the independent C release predictions.

All 158 active commands have passing required C events in the
[command report](retries-commands.md). The [manual options](retries-coverage.md),
[strict fields](retries-fields.md) and [successful fields](retries-accepted.md)
have separate denominators. Of 6,303 modeled [assertion sites](retries-assertions.json),
6,294 matched and nine differed. Another 2,400 sites were gated and
two ignored. The [private C comparison](retries-private.md) retains
54 failed programs. All 56 paired C release predictions passed.

```sh
file=spec/mongodb/8.0/validation/retries-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 2d6370acd0 "$file"
done
```

## Numbered change stream scenarios

The [audit](streams-options.json) covers 16,482 histories at
`5b6dcba277ffed3d09a3d28476b679d86c89a411`, contract `5455b1caa14cead5`.
All 3,325 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,185 / 15,586 | 124,835 / 125,666 |
| 26 supplemental | 1,550 / 1,554 | 16,997 / 17,001 |
| 31 private C | 675 / 729 | Separate peer |

MongoDB passed 141,832 of 142,667 steps. Every scheduled step
had a verdict. Of 4,699 rules, 4,279 passed everywhere, 249 passed at
some sites and 171 passed nowhere. The [comparison index](streams-findings.md)
accounts for 835 failures. A second prediction matched on 685,
neither matched on 52 and 98 had one prediction. Of those failures,
430 followed an earlier failure in the same history.

Compared with the [cursor recovery run](#cursor-recovery-and-namespace-validation),
the pool count and interim disabled-chaining observation passed.
In `voter_sync_primary` the status check at step 12 failed to converge
within 30 seconds. Both ten-second waits for fsync on a prepared
transaction expired again. No newly added change stream step failed.

All 158 active commands have passing required C events in the
[command report](streams-commands.md). The [manual options](streams-coverage.md),
[strict fields](streams-fields.md) and [successful fields](streams-accepted.md)
have separate denominators. Of 6,303 modeled [assertion sites](streams-assertions.json),
6,294 matched and nine differed. Another 2,400 sites were gated and
two ignored. The [private C comparison](streams-private.md) retains
54 failed programs. All 56 paired C release predictions passed.

```sh
file=spec/mongodb/8.0/validation/streams-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 5b6dcba277 "$file"
done
```

## Cursor recovery and namespace validation

The [audit](watches-options.json) covers 16,468 histories at
`69d06f9ee4bd41ce51dc278d6d21b1d9b4c76bbe`, contract `f86b4a3f01b4757f`.
The 58 selections used MongoDB Community 8.0.38 and libmongoc
2.6.1. All 3,314 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,178 / 15,578 | 124,716 / 125,546 |
| 26 supplemental | 1,542 / 1,548 | 16,937 / 16,943 |
| 31 private C | 675 / 729 | Separate peer |

MongoDB passed 141,653 of 142,489 steps. Every scheduled step
had a verdict. Of 4,678 rules, 4,256 passed everywhere, 251 passed
at some sites and 171 passed nowhere. The [comparison index](watches-findings.md)
accounts for 836 failures. A second prediction matched on 685,
neither matched on 52 and 99 had one prediction. Of those failures,
430 followed an earlier failure in the same history. The two
ten-second prepared transaction waits for fsync expired.

The commit counter that differed in the [collection name audit](#collection-names-and-routed-commands)
passed. Two previously observed differences returned. The pool
monitor count advanced from zero to five instead of four in
`pool-recovery-hello-network-error-1` with one clear at the wait.
The [pool repeats](#bulk-messages-and-partial-results) include both counts.
In `voter_chaining_disabled`, step 29 reported the requested secondary.
The later independent convergence check passed.

All 158 active command names have passing required C events in the
[command report](watches-commands.md). The [manual options](watches-coverage.md),
[strict fields](watches-fields.md) and [successful fields](watches-accepted.md)
have separate denominators. Of 6,303 modeled [assertion sites](watches-assertions.json),
6,293 matched and nine differed. The pool counter failure left
one observer site unconfirmed. Another 2,400 sites were gated and
two ignored. The [private C comparison](watches-private.md) retains
54 failed programs. All 56 paired C release predictions passed.

```sh
file=spec/mongodb/8.0/validation/watches-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 69d06f9ee4 "$file"
done
```

## Collection names and routed commands

The [audit](names-options.json) covers 16,436 histories at
`098fe121ee1eadf585d1b848f0b60acb09b7d0bc`, contract `50b9f3b6902b40b6`.
The 58 selections used MongoDB Community 8.0.38 and libmongoc
2.6.1. All 3,295 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 15,160 / 15,561 | 124,530 / 125,361 |
| 26 supplemental | 1,534 / 1,538 | 16,884 / 16,888 |
| 31 private C | 665 / 719 | Separate peer |

MongoDB passed 141,414 of 142,249 steps. Every scheduled step
had a verdict. Of 4,651 rules, 4,232 passed everywhere, 248
passed at some sites and 171 passed nowhere. The [comparison
index](names-findings.md) accounts for 835 failures. A second
prediction matched on 685, neither matched on 52 and 98 had
one prediction. Of the failures, 430 followed a previous
failure in the same history. Two ten-second waits for fsync
while a transaction was prepared ended without a reply.

Compared with the [bulk audit](#bulk-messages-and-partial-results),
the pool count passed and a router counter differed. At step 13 of
`transactions-route_recover_second_publish_write` the original
router reported two single-shard commit initiations where the
predicate required its earlier count. The retry had gone to the
other router. The comparison failed even though the transaction
could be read back.

The [first ten runs](names-router.json) and [second ten runs](names-router-check.json)
repeated this history alone on fresh router pairs. The original
count remained at one in 19 runs and at two in one. Every counter
window passed. These samples leave the original difference
unexplained. The [repeat verifier](router_repeat.py) preserves
the ordered categories and metrics, then replays each predicate
against the recorded BSON int64 counters.

The [command report](names-commands.md) covers all 158 active command
names with passing C events. The [manual option](names-coverage.md),
[strict field](names-fields.md) and [successful field](names-accepted.md)
reports track individual paths. Of 6,303 modeled [assertion sites](names-assertions.json),
6,294 matched and nine differed. Another 2,400 sites were gated and
two ignored. The [private C comparison](names-private.md) retains
54 failed programs. All 56 paired release predictions passed.

```sh
file=spec/mongodb/8.0/validation/names-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 098fe121ee "$file"
done
```

Use the frozen revision to check both samples. Pass `--repeat`
in place of `--verify FILE` to collect another ten router pairs
with the cached MongoDB binaries.

```sh
(
  set -e
  root=$(mktemp -d ./router-audit.XXXXXXXX)
  trap 'rm -rf -- "$root"' EXIT
  git archive 098fe121ee -- scripts/test_mongodb.sh scripts/mongodb_in_container.sh \
    spec/mongodb/8.0 tests/mongodb/reference.json tests/mongodb/contract | tar -C "$root" -xf -
  here=spec/mongodb/8.0/validation
  for sample in "$here/names-router.json" "$here/names-router-check.json"
  do
    scripts/mongodb_container.sh env PYTHONPATH="$root/spec/mongodb/8.0:$root/tests/mongodb/contract" \
      python3 -B "$here/router_repeat.py" --verify "$sample"
  done
)
```

## Bulk messages and partial results

The [audit](batches-options.json) covers 16,236 histories at
`7b71156746a20578ba09e7b9e704b4298bddbe91`, contract `a4a0cce8876fef40`.
All 3,272 offline tests passed. The 58 selections used MongoDB
Community 8.0.38 and libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 14,958 / 15,358 | 123,131 / 123,961 |
| 26 supplemental | 1,532 / 1,537 | 16,879 / 16,884 |
| 31 private C | 665 / 719 | Separate peer |

MongoDB passed 140,010 of 140,845 steps. Every scheduled step
had a verdict. Of 4,615 rules, 4,196 passed everywhere, 248
passed at some sites and 171 passed nowhere. The [comparison
index](batches-findings.md) accounts for 835 failures. A second
prediction matched on 685, neither matched on 52, and 98 had a
single prediction. Of the failures, 430 followed an earlier
failure in the same history.

Three additional bulk steps failed since the [expression audit](#expression-results-and-calendar-inputs).
One operation produced a single command across the predicted
split. Two ordered writes returned no partial result. All three
matched the independent release predictions. The disabled-chaining
step passed this time. A separate pool count failed.

For `pool-recovery-hello-network-error-1`, the event and data
checks passed. The server entry count rose by five where the
schedule required four. The [ten fresh deployments](batches-pool.json)
repeated only this history. Nine reported four entries and one
reported five. A [second set of ten](batches-pool-check.json)
run through the published sampler reproduced that same distribution.
All twenty observed one pool clear at the wait.
The samples preserve the original mismatch and provide no evidence
about its cause. The [assertion index](batches-assertions.json)
keeps the associated operation unconfirmed. Of 6,303 modeled
assertions, 6,293 matched and nine differed. Two other sites
were ignored and 2,400 were gated.

The [private C results](batches-private.md) retain 54 failed
programs. The [command report](batches-commands.md) records a
passing required C event for every active command. See the
[manual option](batches-coverage.md), [strict field](batches-fields.md)
and [successful field](batches-accepted.md) tables for the limits
of those results.

```sh
file=spec/mongodb/8.0/validation/batches-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 7b71156746 "$file"
done
```

Use the [pool verifier](pool_repeat.py) with the original
harness and either sample file. To repeat the experiment with cached dependencies,
replace the two arguments beginning with `--verify` with
`--repeat`. It prints new JSON without changing the archived samples.

```sh
python3 - <<'CHECK_POOL'
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory, TemporaryFile

here = Path("spec/mongodb/8.0/validation")
with TemporaryDirectory(dir=".") as root, TemporaryFile() as archive:
    run(["git", "archive", "7b71156746", "--", "scripts/test_mongodb.sh",
         "scripts/mongodb_in_container.sh", "spec/mongodb/8.0",
         "tests/mongodb/reference.json", "tests/mongodb/contract"], stdout=archive, check=True)
    archive.seek(0)
    run(["tar", "-C", root, "-xf", "-"], stdin=archive, check=True)
    run(["scripts/mongodb_container.sh", "env",
         f"PYTHONPATH={root}/spec/mongodb/8.0:{root}/tests/mongodb/contract",
         "python3", "-B", here / "pool_repeat.py", "--verify", here / "batches-pool.json"], check=True)
CHECK_POOL
```

## Expression results and calendar inputs

The [audit](expressions-options.json) covers all 16,199 histories
at `3f57d580591525f52e860a423e3c7f0246be1f31` with digest `92c865a98cd9e5ce`.
All 3,248 offline tests passed. Each of the 58 selections ran against
MongoDB 8.0.38 or a private peer with libmongoc 2.6.1.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 14,932 / 15,329 | 122,936 / 123,763 |
| 26 supplemental | 1,520 / 1,525 | 16,744 / 16,749 |
| 31 private C | 665 / 719 | Separate peer |

MongoDB passed 139,680 of 140,512 steps. There were no blocked,
unconfirmed or unchecked steps. The [comparison index](expressions-findings.md)
records 832 failures, including two timeouts on fsync during a
prepared transaction. Of these, 682 matched a second reading,
52 matched neither, and 98 had a single prediction. There were
430 failures after an earlier failure in the same history.
Of 4,592 scheduled rules, 4,178 passed everywhere, 243 at some
sites and 171 nowhere.

The 15 additional failures since the [control audit](#conditional-controls-and-strict-visibility)
include 14 steps checking date expressions and their effects, with
an independent prediction matching all 14. In the remaining step
the member reported a requested secondary with chaining disabled.
The subsequent check after another write passed. The
[private C index](expressions-private.md) distinguishes the 54
failed public predictions from the release controls.

The [assertion index](expressions-assertions.json) records 6,294
matches, nine differences, two ignored and 2,400 gated assertions.
All 375 conditional cases have independent controls. The
[command index](expressions-commands.md) records a passing required
C event for all 158 active commands. The [strict success index](expressions-accepted.md)
has passing wire and C checks for 197 of 212 scheduled local fields
and 17 of 20 generic fields. See [restricted fields](expressions-fields.md)
and [manual options](expressions-coverage.md) for individual outcomes.

```sh
file=spec/mongodb/8.0/validation/expressions-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 3f57d58059 "$file"
done
```

## Conditional controls and strict visibility

The [audit](controls-options.json) at
`1c8e71e2446fce017c898a7786455419d0a802e6` has digest `28b7056eff4ceee0`.
It covers all 14,695 histories in 58 selections with MongoDB 8.0.38
and libmongoc 2.6.1. All 3,225 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 13,436 / 13,825 | 114,756 / 115,569 |
| 26 supplemental | 1,521 / 1,525 | 16,745 / 16,749 |
| 31 private C | 665 / 719 | Separate peer |

All 375 conditional cases have passing independent local controls.
The [assertion index](controls-assertions.json) links 327 to explicit
histories and 48 to server controls. These controls exercise the
available prerequisites. The original 2,400 gated assertions still
lack live verdicts. Nine of 6,303 executable assertions differed.

MongoDB passed 131,501 of 132,318 steps. None were skipped. The
[comparison index](controls-findings.md) records all 817 failures
including two prepared-transaction fsync timeouts. A separate reading
matched 513, neither matched 52 and 252 had one prediction. Of
4,562 scheduled rules, 4,169 passed at every site, 225 at some sites
and 168 at none. In the [private C index](controls-private.md), all
54 failing public programs have passing release-specific controls.

The [command index](controls-commands.md) has a passing required C
event for all 158 active commands. The [successful strict field index](controls-accepted.md)
records wire and C success together for 197 of 212 scheduled local
fields and 17 of 20 generic fields. It records visibility limitations
separately. See [restricted fields](controls-fields.md) and
[manual options](controls-coverage.md) for the individual trials.

```sh
file=spec/mongodb/8.0/validation/controls-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 1c8e71e244 "$file"
done
```

## Projections and modification images

The [audit](projections-options.json) at
`fee7328d7a10951b39e2fed005351d50315b2ce0` has digest `2d576c3a783e6946`.
It covers 14,651 histories in 58 selections on MongoDB 8.0.38 and
libmongoc 2.6.1. All 3,205 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 13,427 / 13,816 | 114,707 / 115,520 |
| 26 supplemental | 1,450 / 1,455 | 15,382 / 15,387 |
| 31 private C | 665 / 719 | — |

The [comparison index](projections-findings.md) groups 818 failed
steps and 54 failed programs into 69 topics. All scheduled MongoDB
steps have verdicts. There are 394 affected history selections and
424 failures after earlier failures. Of 1,823 comparisons, 219
matched both predictions, 1,039 the primary only, 513 the second only
and 52 neither. Another 253 failed steps had no second prediction.

Six new differences are the same three date expressions in wire
and C projections. The server accepted both repeated time zone
inputs and the year width case. The disabled chaining check also
differed. The transaction lookup metric and failpoint minimum wait
passed in this run. Both prepared fsync deadlines expired.

All 4,542 rules were scheduled. Of these 4,147 passed everywhere,
228 in part and 167 nowhere. All 158 active commands have a passing
required C event. The [command index](projections-commands.md)
counts 35,968 passing required events out of 36,298.
See [manual options](projections-coverage.md),
[restricted fields](projections-fields.md) and
[successful strict fields](projections-accepted.md). The last index
has wire and C successes for 197 of 212 scheduled command fields
and 17 of 20 generic fields.

Nine of 6,303 executable [assertions](projections-assertions.json)
differed. At this revision 292 conditional cases had passing
explicit controls, 48 had passing server controls and 35 lacked
either. [Private C checks](projections-private.md) retain the
54 disagreements separately from their passing release controls.

```sh
file=spec/mongodb/8.0/validation/projections-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision fee7328d7a "$file"
done
```

## Required C events for every active command

The [audit](events-options.json) at
`5b437416fedcb521a59571cf9618cc2d9dbaa6d7` has digest `8bad3a5a96030f64`.
It covers 13,138 histories over 58 selections on MongoDB 8.0.38 and
libmongoc 2.6.1. All 3,178 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,922 / 12,306 | 107,737 / 108,545 |
| 26 supplemental | 1,447 / 1,452 | 15,367 / 15,372 |
| 31 private C | 665 / 719 | — |

Every active command has a passing required C event and a passing
command error in the [command index](events-commands.md). Of the 158,
154 have successful replies. Six shutdown cases pass on clean exit.
Community cannot return the Enterprise audit successes for
`getAuditConfig`, `setAuditConfig` or `logApplicationMessage`.
There are 32,481 passing required started events among 32,808.
Independent reconstruction from the manifest, selection order and
failed positions reproduces the full command evidence.

The [comparison index](events-findings.md) groups 813 failed steps
and 54 failed programs into 70 topics. Every MongoDB step has a
verdict. There were 389 affected history selections and 424 failures
after earlier failures. Of 1,823 independent comparisons, 219 matched
both predictions, 1,039 the primary only, 513 the second only and
52 neither. Another 248 failed steps lacked a second prediction.
The two explanations at exactly 5 percent still disagreed. Both
prepared fsync deadlines expired. One minimum wait was 79.755 ms
against an 80 ms requirement. Retain each result.

All 4,512 rules were scheduled. Of these 4,119 passed everywhere,
226 in part and 167 nowhere. [Stable API evidence](events-accepted.md)
pairs wire and C successes for 197 of 212 scheduled command fields
and 17 of 20 generic fields. See [restricted fields](events-fields.md)
and [manual options](events-coverage.md) for the other measures.
Nine of 6,303 executable [published assertions](events-assertions.json)
differed. Conditional cases include 292 passing explicit controls,
48 passing server controls and 35 without either. Each failed
[private program](events-private.md) has a separate passing release
control.

```sh
file=spec/mongodb/8.0/validation/events-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 5b437416fe "$file"
done
```

## Sampling and deadline evidence

The [frozen audit](sampling-options.json) at
`3e1693118ee526e36e7c3621992cadf9c662ee94` has digest `9998285406b2c770`.
It covers 13,119 histories over 58 selections on MongoDB 8.0.38 and
libmongoc 2.6.1. All 3,158 offline tests passed.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,900 / 12,283 | 107,429 / 108,244 |
| 26 supplemental | 1,446 / 1,452 | 15,366 / 15,372 |
| 31 private C | 665 / 719 | — |

The [comparison index](sampling-findings.md) groups 821 failed steps
and 54 failed programs into 70 topics. All MongoDB steps have a
verdict. There were 389 affected history selections and 432 failures
after an earlier failure. Of 1,821 independent comparisons, 219 matched
both predictions, 1,039 the primary only, 513 the second only and 52
neither. Another 256 failed steps lacked a second prediction.

Ten local sampling plan checks rejected the shape of a split pipeline.
The later check in `2c58f716db` validates the trailing limit against
the requested sample size. Its separate rerun passed 115/117 steps.
Both explanations at exactly 5 percent still disagreed. The six view
plans agreed with a separate prediction about optimization. Keep the
original scores. The prepared fsync deadlines, a minimum wait and the
disabled chaining check failed here. Nine of 6,303 executable
[published assertions](sampling-assertions.json) differed. The
conditional cases include 292 passing local and 48 passing server
controls, with 35 cases lacking a separate control.

All 4,499 rules were scheduled. Of these 4,104 passed everywhere,
227 in part and 168 nowhere. The [command index](sampling-commands.md)
credits mandatory C events on 138 active pages. See the
[manual options](sampling-coverage.md), [strict successes](sampling-accepted.md),
[restricted fields](sampling-fields.md) and [private driver pairs](sampling-private.md).
Every failed private program has a separate passing release control.

```sh
file=spec/mongodb/8.0/validation/sampling-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision 3e1693118e "$file"
done
```

## Private driver profiles and command evidence

The [combined audit](profiles-options.json) covers
`fabe32b8c734754e0380a6cd26b22d4b06ef7abf`, digest `24df54eede7f5b08`.
MongoDB 8.0.38 and libmongoc 2.6.1 ran 58 selections with 12,981
distinct histories. The MongoDB selections passed 3,107 offline tests.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,829 / 12,200 | 106,648 / 107,443 |
| 26 supplemental | 1,332 / 1,336 | 14,150 / 14,154 |
| 31 private C | 665 / 719 | — |

The [private program index](profiles-private.md) checks 56 public
programs against separate release controls. Both passed in two
pairs. Only the release control passed in the other 54. All 22
additional URI fixtures excluded by the published C runner passed
their release controls. Of 4,713 private calls, 4,568 passed,
44 failed, ten were interrupted and 91 lacked a URI handle.

The [command index](profiles-commands.md) covers 158 active pages.
All have a passing expected command error, 154 have a passing
success and 138 have a mandatory C event on a passing call.
The [strict successes](profiles-accepted.md) show 212 local and
20 shared declarations in passing histories. The wire and C paths
both cover 197 local and 16 shared declarations. See the
[unstable fields](profiles-fields.md) and the [manual options](profiles-coverage.md)
for negative controls. There are 455 passing manual paths and 373
passing single-field pairs.

The [comparison index](profiles-findings.md) accounts for 799 failed
MongoDB steps and 54 failed private programs across 64 topics.
All MongoDB steps have verdicts. Of 375 affected history selections,
some have multiple failures. There were 424 failures after an earlier
failure. Among 1,809 independent checks, both expectations matched in
219 cases, only the primary in 1,038, only the second in 500 and
neither in 52. Another 247 failed steps had no second expectation.
The disabled chaining check passed on this run. Both prepared fsync
deadlines were missed. All ten literal examples passed.

All 4,452 rules were scheduled. Of these 4,073 passed everywhere,
213 in part and 166 nowhere. Nine of 6,303 executable published
assertion sites differed. Separate checks for conditional cases
passed 290 local and 48 server controls, with 37 cases lacking
a separate control.

```sh
file=spec/mongodb/8.0/validation/profiles-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report private_profiles
do
  python3 tests/mongodb/contract/"$tool".py --revision fabe32b8c7 "$file"
done
```

## Stable declaration acceptance

The [command report](stable-commands.md) accounts for all 161 pages.
Of the 158 active commands, 154 have passing success and error cases,
one has clean exit and error cases, and three Enterprise audit
commands have only errors. There are 138 names with a passing
mandatory C command event. The frozen audit predates per-event
position links.

The [combined audit](stable-options.json) covers
`8cfc376e2c7c54226c05141205fa3cc88fd1fa76`, digest `afd4467aeb48ec8b`.
MongoDB 8.0.38 and libmongoc 2.6.1 ran 58 selections with 12,965
distinct histories. Each MongoDB selection passed 3,090 offline tests.
An [earlier selection](stable-interrupted.json) stopped checking
52 steps after the cleanup request in `dedicated_occupied` exceeded
120 seconds. The main selection was repeated in full.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,811 / 12,182 | 106,434 / 107,229 |
| 26 supplemental | 1,331 / 1,336 | 14,149 / 14,154 |
| 31 private C | 664 / 718 | — |

The [acceptance report](stable-accepted.md) counts a strict success
only if the whole operation passed. MongoDB passed 3,299 of 3,303
selected commands. All 212 planned command-specific declarations
and all 20 shared arguments have passing cases in complete histories.
Of these 195 command-specific and 13 shared declarations have
successful examples on both the wire and C paths. The counts
are specific to the frozen revision.

The 20 other command-specific fields have explicit restrictions.
Fifteen have unstable ancestors. The other five concern an excluded
encrypted schema array, two child identifiers on parent session
termination, a temporary collection flag and an unprepared commit
timestamp. All 32 distinct rejection and control pairs passed their
full histories. The [unstable field report](stable-fields.md) still
has 22 failed steps in 18 histories. The independent checks now
match at all 16 positions carrying two predictions.

The [index](stable-findings.md) covers 800 failed MongoDB steps and
54 failed private C programs in 65 topics. All steps have verdicts.
Of 376 affected history selections, some have multiple failures.
There were 424 failed steps after an earlier failure. A second
predicate matched in 500 cases and neither matched in 52. The
remaining 248 had no second predicate. Of all 1,809 comparisons,
both matched in 219 cases and only the primary matched in 1,038.
All ten literal examples passed.

The two background compaction and two lookup counter positions
that failed on the preceding revision passed here. The disabled
chaining selection failed its source check. The two prepared fsync
deadlines were again missed. Each run stands independently.

All 4,442 rules were scheduled. Of these 4,060 passed everywhere,
216 in part and 166 nowhere. The [option report](stable-coverage.md)
records 455 passing manual paths and 373 passing single-field pairs.
Of 4,710 private calls, 4,565 passed, 44 failed, ten were interrupted
and 91 lacked a URI handle. Nine of 6,303 executable published
assertion sites differed. Conditional cases have 290 passing
separate local checks, 48 passing server controls and 37 without
a separate control.

Reproduce the indexes with the current directive classification.
The strict acceptance projections and history hashes were also
verified against the frozen executable specification.

```sh
file=spec/mongodb/8.0/validation/stable-options.json
for tool in reference_findings option_report assertion_evidence strict_report stable_report command_report
do
  python3 tests/mongodb/contract/"$tool".py --revision 8cfc376e2c "$file"
done
```

## Strict version one fields

The [combined audit](strict-options.json) covers
`445b660fe1ddb4bd387b4d8f5b29afa1f3333e92`, digest `7cff709293e26ea1`.
MongoDB 8.0.38 and libmongoc 2.6.1 ran 58 selections with 12,425
distinct histories. Each MongoDB selection passed 3,029 offline tests.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,269 / 11,642 | 103,659 / 104,458 |
| 26 supplemental | 1,332 / 1,336 | 14,150 / 14,154 |
| 31 private C | 664 / 718 | — |

The [field report](strict-fields.md) distinguishes declaration counts
from isolated tests. Of 90 paths where instability first appears, 87
can be tested without an unstable sibling and 81 passed all associated
histories. Three require a sibling. Of 208 controls, 204 passed.
Of 208 trials, 190 passed. Eight independent readings matched.
The full strict field selection passed 1,069 of 1,091 steps.

Every MongoDB step had a verdict. The [index](strict-findings.md)
groups 803 failed steps and 54 failed private C programs into 66
topics. Of 377 affected history selections, some have several failed
steps. In total 426 failures followed a prior failure. Among the
803, a second predicate matched in 492 cases and neither matched
in 52. The remaining 259 had no second comparison. Of all 1,799
comparisons, both predicates matched in 219 cases and only the primary
matched in 1,036. The ten literal examples all passed.

Of the 762 previously failed positions, 761 failed again. The
disabled chaining check passed. The 42 additional failures comprise
16 Sunday week and weekday directive comparisons, 22 strict field
checks, two background compaction calls and two lookup transaction
counter checks. The independent readings matched all 16 directive
comparisons and eight strict field checks. The prior and later
checkpoints provide separate observations for the last four failures.
Two prepared transaction tests received no fsync reply within their
ten-second observation periods. These count as failed steps.

All 4,387 rules were scheduled. Of these 4,007 passed everywhere,
215 in part and 165 nowhere. The [option report](strict-coverage.md)
records 455 passing manual paths and 373 passing single-field pairs.
Of 748 declaration paths, 701 have passing pairs and 20 have passing
writer or overlap schedules. Of 4,710 private calls, 4,565 passed,
44 failed, ten were interrupted at a peer rejection and 91 lacked
a URI handle. Of 6,303 executable published assertion sites, nine
differed. Of the conditional cases, 290 passed a separate local check
and 48 a server control. Another 37 had no separate control.

A router startup failure left three histories blocked in an earlier
attempt. Two subsequent full selections left tails after
[resharding decisions](strict-interrupted.json) and
[range cleanup](strict-delayed.json). These have 21 and 34
unchecked steps respectively. The complete main selection was
repeated on the same frozen revision. No verdicts were spliced.

Reproduce the indexes using the reporting tools with the directive
and lookup classifications. The frozen runner's directive index
assigned two topics to one format check. The current index retains
both rules and counts the position once.

```sh
file=spec/mongodb/8.0/validation/strict-options.json
for tool in reference_findings option_report assertion_evidence strict_report
do
  python3 tests/mongodb/contract/"$tool".py --revision 445b660fe1 "$file"
done
```

## Calendar and arithmetic

The [combined audit](calendar-options.json) covers
`b794b63688471d4905d4e59cf824c80dfeddb1cc`, contract digest
`50a1a5abbe980085`. All 58 selections used this revision with
MongoDB 8.0.38 and libmongoc 2.6.1. There were 12,172 distinct
histories. The MongoDB selections passed 2,990 offline tests each.
See the [milestone log](../progress.md) for later targeted runs.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 11,077 / 11,422 | 102,338 / 103,095 |
| 26 supplemental | 1,265 / 1,270 | 13,699 / 13,704 |
| 31 private C | 664 / 718 | — |

All 116,799 MongoDB steps had verdicts. The [comparison index](calendar-findings.md)
groups 762 failed steps and 54 failed private programs into 61 topics.
Among the failed steps, 468 matched a second prediction, 52 matched
neither and 242 had no second comparison. In 350 affected history
selections, 412 failures followed an earlier failure. This distinction
does not establish causation. Across 1,775 separate comparisons, both
predictions matched at 218 positions and only the primary matched at
1,037. All ten literal examples passed.

Of 464 previous failed positions, 462 failed again. The two exceptions
were the primary sync check and the single-shard recovery counter,
both of which also passed in the [separate repeats](boundaries-repeats.json).
The 300 new failed positions break down as follows.

| Trial family | Second matched | Neither | No comparison |
|---|---:|---:|---:|
| Arithmetic plans | 75 | 0 | 123 |
| Shifts across the epoch | 64 | 0 | 0 |
| Calendar input | 20 | 2 | 0 |
| ObjectId seconds | 12 | 0 | 0 |
| Time zone argument | 2 | 0 | 0 |
| Rounding boundary | 2 | 0 | 0 |

Of 4,347 scheduled rules, 3,977 passed everywhere, 206 in part
and 164 nowhere. The [option report](calendar-coverage.md) records
455 passing manual options and 373 passing single-field pairs.
Of 748 declaration paths, 701 have passing synchronous pairs,
20 more have complete writer or overlap controls and 12 require
omission. Six have passing examples for every tag, two are ignored,
one has a competing declaration and six lack a passing scheduled pair.

Of 4,710 private calls, 4,565 passed and 44 failed. A peer rejection
interrupted ten calls and a missing URI handle blocked 91. Of 6,303
executable assertion sites, 6,294 passed. Another 2,400 are gated
and two explicitly ignored. Separate controls passed for 286
conditional cases locally and 16 on the server. The other 73 had
no separate witness on this revision.

Reproduce the indexes with

```sh
file=spec/mongodb/8.0/validation/calendar-options.json
python3 tests/mongodb/contract/reference_findings.py --revision b794b63688 "$file"
python3 tests/mongodb/contract/option_report.py --revision b794b63688 "$file"
python3 tests/mongodb/contract/assertion_evidence.py --revision b794b63688 "$file"
```

## Boundary and driver controls

The [combined audit](boundaries-options.json) covers
`58faffa59bec6a207cdbc0e17e11a9ab4e50540d`, contract digest
`82953c5f41ef05db`. It records 11,972 distinct histories across 58
selections with MongoDB 8.0.38 and libmongoc 2.6.1. The MongoDB
selections each passed 2,960 offline tests. The [milestone log](../progress.md)
distinguishes later date and arithmetic checks.

| Selection | Histories or programs passed | MongoDB steps passed |
|---|---:|---:|
| Main | 10,997 / 11,223 | 100,041 / 100,500 |
| 26 supplemental, initial | 1,264 / 1,270 | 13,698 / 13,704 |
| 26 supplemental, latest | 1,265 / 1,270 | 13,699 / 13,704 |
| 31 private C | 663 / 717 | — |

Every MongoDB step has a verdict. The initial run gave 113,739
passes in 114,204 steps. The default selection by latest complete
report gives 113,740. The [repeat record](boundaries-repeats.json)
preserves the initial pool selection and both audit digests. The other
57 report hashes are identical. The initial network recovery counter
went from zero to five and the repeat from zero to four. Both observed
one pool clear at the wait. Only the repeat met the counter requirement.

The [comparison index](boundaries-findings.md) groups 464 failed
MongoDB steps and 54 failed private programs into 60 topics. Of
the failing steps, 282 matched a second prediction, 50 matched
neither and 132 had no second comparison. There were 231 affected
history selections and 233 failures after an earlier failed step.
An earlier failure need not explain a later one. Across all 1,527
independent comparisons, both predictions matched at 219 positions
and only the primary matched at 976. All ten literal examples passed.

All 424 failed positions from the [command argument audit](#command-arguments-and-encrypted-fields)
failed again. The 40 additional positions comprise

* Ten multi-document updates of null array locations. Each matched
  the separate prediction based on presence of the addressed element.
* Twenty-four isolated R40 intervals and four R40 cases at two scales.
  The integer-coefficient and formula readings remain distinct.
* One secondary still reporting the other secondary as its sync source
  after 30 seconds and one additional single-shard commit initiation
  reported during second-router recovery. The original failures remain.
  The same histories passed in separate `voter-sync` (21/21) and
  `router-recovery` (98/98) selections. These add no main-suite credit.

Of 4,308 rules, 3,968 passed everywhere, 180 in part and 160 nowhere.
The [option report](boundaries-coverage.md) records 455 accepted
manual paths and 373 passing single-field pairs. Of 748 declaration
paths, 701 have passing synchronous pairs, 20 more have complete
writer or overlap controls and 12 require omission. Of the rest, six
have passing examples for every tag, two are ignored and one has a
competing declaration. Six have scheduled pairs without a pass.

Of 4,706 private calls, 4,561 passed and 44 failed. A peer rejection
interrupted ten calls and a missing URI handle blocked 91. The
separate URI controls passed 157 calls in 34 programs. They do not
replace the blocked calls. Of 6,303 executable assertion sites, 6,294
passed. Another 2,400 are gated and two explicitly ignored. Separate
controls passed for 286 conditional cases locally and 16 on the server,
leaving 73 without a separate witness.

Reproduce the indexes with

```sh
file=spec/mongodb/8.0/validation/boundaries-options.json
python3 tests/mongodb/contract/reference_findings.py --revision 58faffa59b "$file"
python3 tests/mongodb/contract/option_report.py --revision 58faffa59b "$file"
python3 tests/mongodb/contract/assertion_evidence.py --revision 58faffa59b "$file"
```

## Reading command evidence

New reports include `commandEvidence`. Compare `planned` with
`passed` on the same revision. This section uses the public command
inventory from `coverage --matrix`. It includes the default selection
and the private deployment programs listed in `suites`. Fault injectors,
setup-only commands, the legacy greeting, shell helpers and synthetic
C peers do not add public OP_MSG evidence. Repeated setup programs
in the schedule count as extra copies. Count a position once, and
only if it passed in every scheduled copy for that selection. A failed
comparison, blocked program, unconfirmed silent write or unchecked
tail earns no credit. An independent successful follow-up may count.

For each command, `profiles` counts passed outcomes and `example`
locates one confirmed position per outcome by history and one-based
step. Use that position in the frozen contract to inspect its rules.
An `ok` is a command envelope. It can contain item or write concern
errors. An `error` is a required command rejection. A mixed alternative,
silent write or clean exit cannot establish either. A required command
event counts only when the enclosing C call passed. An optional event
earns no credit for presence.

In `paths`, a positive input witness requires a successful envelope
with the path supplied. Manual cells marked as intentional type
mismatches are excluded. A positive reply witness requires the
field on every allowed branch of a successful reply. `missedPositive`
means that no scheduled positive position passed. `passedOtherOnly`
means a different check passed and no positive was planned.
Older snapshots include descendants of an excluded parent under
`noSite`. Input presence alone cannot establish the effect of an option.

Reports with `commandEvidence.replyConditions` distinguish an omitted
parent from an untested path. The `paths` summaries cover
command-specific, generic and manual replies. Each path contributes
to one of the following groups.

* Positive paths require the field on every allowed success branch.
* `passedConditional` requires a passed optional-field predicate at a
  named site on every listed command. See `optionalReplies` in the
  suite results for observed parent and field counts. A passed
  predicate alone gives no credit for observing the field.
* `passedOmission` requires a passed absence check on every listed
  command. The corresponding missed counts identify a missing pass.
* `excludedByParent` has no child predicate. Read `excludedChildren`
  beside the named parent to see which paths are excluded. Only
  the parent can receive omission credit.

For each [reviewed condition](../mongo80/reply_scope.py), compare
`planned` and `passed` in `positions` for the named rule. A
separate `requiredAt` identifies a path that is mandatory elsewhere.
Its positive position cannot satisfy the optional or omission check.
Shared reply declarations use `*` for the command. In particular
`hello.readOnly` cannot satisfy a transaction participant check.

The `functions` section separates deployment calls, getters checked
inside callbacks, local-only declarations and libbson time helpers.
A deployment position earns credit for its explicit API and required
getters. A local program gives credit to its APIs only after the whole
program passes. The `uncredited` lists name declarations without any
passing witness in that category. Incidental calls in the adapter
are excluded. A passing witness covers its stated behavior only.

## Reading rule and operator evidence

Use `ruleEvidence` to locate untested requirements and failed
positions. Start with `unscheduled` for registered rules without a
test. Subtract `withCredit` from `scheduled` to count tested rules
with no passing position. Subtract `allSites` from `withCredit` to
count rules with partial evidence. The `layers` table separates wire,
server and client rules. For each rule in `gaps`, read `planned` and
`passed`, then use `firstUncredited` to inspect the suite, profile,
history and one-based step where applicable. The channel and profile
counts within a gap include only missing credit.

This ledger includes **every scheduled copy**, including repeated
setup histories and separate control suites. Each rule counts once
per use in its channel. A failed position withholds credit from
every rule at that position. It cannot identify which individual
predicate failed. A rule can occur across several channels and
profiles, so their distinct rule totals overlap.

| Channel | Unit and condition for credit |
|---|---|
| `steps` | One rule at one confirmed MongoDB step, including C calls against a deployment |
| `probes` | A separately matched public requirement, even if the primary predicate disagrees |
| `examples` | A separately matched published example within a successful C call |
| `programs` | One distinct rule per private driver program, only if the entire program passes |

Private programs are grouped under `driver-model/<suite>`. A
blocked or unobserved check stays in the denominator. A narrow
example earns no credit from a passing general result alone.

`commandEvidence.operators` uses the same public positions and
copy policy as the command table. Count each symbol in its own
syntactic role once per raw request or required command event.
`passedOK` requires a passing command success without explicit item
errors. `passedError` requires a passing command rejection. `passedC`
requires a passing C call with a required command event, including
events on error paths. `both` requires `passedOK` and `passedC`.
`formsWithGaps` includes missing pairs and missed individual
positions. A required rejection may concern a different part of the
request. For the exact syntax and source scope consult the
[operator inventory](../coverage.md#operator-inputs-by-role).

## Reading private driver calls

Each new `driver-model` suite also counts C calls in `calls`. These
programs run locally or use a scripted peer. Keep their results separate
from live MongoDB steps. The counts partition the calls in the frozen
plans.

| Bucket | Required evidence |
|---|---|
| `matched` | All calls in passing programs plus individually checked matches in failing programs |
| `failed` | Individual predicate violations in a complete array of call observations |
| `uncheckedAfterFailure` | Later calls whose prerequisites or results remain unverified |
| `blockedByMissingURI` | Getters and disposal skipped because a required parser handle was null |
| `peerInterrupted` | A private peer rejected a frame while this synchronous call was active |
| `unattributed` | All calls in programs where no individual violation can be established |

`callMismatch` identifies the one-based step, API and rules from the
plan. The auditor rechecks each field and computes the remaining
counts. The first call audit stopped at the first failure. Subsequent
runs use [precompiled conditions](../../../../tests/mongodb/contract/driver_tail.py)
to decide whether the later calls can be checked. A `postFailure`
condition applies to that same observation. It cannot change the
public verdict or earn rule or declaration credit for a failed program.

* A valid negative timeout with the release warning behavior still
  permits the original string getter and disposal. If parsing returns
  no URI, require the release rejection and the adapter's exact inert
  results for every skipped call before marking them blocked.
* A late application name, a short destination write or a GridFS
  stream status must satisfy the corresponding pinned 2.6.1 condition.
  The remaining requests, peer replies and later predicates must agree
  in both profiles.
* A guarded null accept on the listener still permits destruction of
  that listener. Preserve the lower bound on elapsed time.

Run the original suffix predicates with a copy of the checked bindings.
Count `matchedAfterFailure` until the end or a second mismatch. In the
latter case validate its position too and leave the rest unchecked.

`peerMismatch` instead locates a discrepancy in a private exchange.
`phase` identifies the initial handshake, a request within the script
or an extra request after it. `prior` counts preceding scripted events,
including pushed replies where applicable. A protocol position alone
leaves all the calls in that program unattributed.

The [call boundary check](../../../../tests/mongodb/contract/peer_calls.py)
applies to registered synchronous scripts for batch inserts, exhaust
cursors, a single metadata ping, GridFS removal and rejected uploads.
Send one adapter request at a time on a persistent channel. The peer
records the open call when it rejects the exchange. Require the phase
and event count to lie within that final network call's interval.
Its only permitted successors are the exact local operations in the
compiled program, such as reading a file descriptor, closing the stream
or unregistering callbacks.

For `peerCalls` recheck all preceding predicates and each local
successor. Discard bindings from the interrupted call. Count its
result as `peerInterrupted` even if its public reply matched. Record
whether the observations matched, differed or contained invalid BSON
in a fully received frame. No continuation is possible from a missing
length, invalid size or truncated body. Count `refusedConnections`
only when the peer rejects a reconnect before reading its greeting
and during that same call. A different script, another type of peer
failure or any failed surrounding check prevents this attribution.
The original peer failure remains in the report and the program earns
no rule or declaration credit. The audit exports positions without
BSON values, exception messages or wire data.

## Reading the comparison index

Use a Git checkout containing the revision named for the audit. Run
[reference_findings.py](../../../../tests/mongodb/contract/reference_findings.py)
from the repository root on the host. For example, to reproduce the
index for the first audit with private call positions, run

```sh
python3 tests/mongodb/contract/reference_findings.py \
  --revision 74d9a0ca7 spec/mongodb/8.0/validation/driver-calls.json
```

Add `--json` for the exact history and position of each comparison,
the SHA-256 of the audit, the clauses and their source ranges, and
the decision behind each independently checked reading. The script
reads Git objects directly. It can run with a newer working tree.
The revision must reproduce the contract and history manifest.

Use only a reconciled `reference-report` result. The index groups
observations after validation. It does not read the original BSON,
replay the tests or award rule credit. A step contributes one
failure even when it includes several predicates. A private program
contributes one failure even when a guarded continuation checks
more calls. The subject of a general driver assertion can depend
on its exact history. The JSON retains the original position rules
separately from the clauses selected for review. New failure types
without a mapping remain visible under *Needs classification*.

Compare independent predictions on the same reply. All MongoDB steps
must have a verdict to do this. If a primary step fails while the
independent check passes, inspect the original position before
deciding whether those predicates disagree about the same field.
The [review ledger](../reviews.json) records source interpretations.
A server observation cannot silently change a clause.

## Reading published assertion evidence

In reports with `assertionEvidence`, each modeled Unified Test Format
assertion has a named witness. Use the history in the case inventory
unless the [assertion index](../inventory/assertions.jsonl) supplies a
specific `serverHistory`, `helperHistory` or `observerHistory`.
The auditor checks each witness against its scheduled selection.
The `selections` array lists only the histories needed by the index.
The `siteCounts` total includes each assertion once, even if several
cases share a history. The `casesByModeledSites` total measures cases
by these assertions alone. Neither count establishes full command
coverage or the outcome of other calls in the case.

| Site verdict | Evidence |
|---|---|
| Matched | The reviewed witness passed, or the observer verified this position separately after isolating another failure. |
| Different | A verified difference identifies this source pointer. |
| Unconfirmed | The associated witness was blocked or failed without an individual result for this assertion. |
| Gated | A version, author or deployment condition still prevents this source check. |
| Ignored | The test explicitly suppresses the result and error. |

A failure in a pool program can cover many assertions. For the
checkout count before cursor close, require every other result,
event, fault and cleanup observation before attributing the mismatch
to that operation. For an out-of-order pool clear, check all the
events with their fields in the recorded order. Count the difference
at the event group and each position whose expected event changed.
The [checker](../../../../tests/mongodb/contract/assertion_difference.py)
binds these diagnoses to three exact schedules and the authenticated
standalone case. The parent program and its failed step retain their
original verdicts.

To look up the source positions in a reconciled report, use the
commit that generated the histories. For example, after running the
complete selections on the checked-out revision, use

```sh
python3 tests/mongodb/contract/assertion_evidence.py reference.json \
  --revision "$(git rev-parse HEAD)" --upstream 'load_balancers/cursors.json#3'
```

Omit `--upstream` for totals and all unconfirmed and differing sites.
The reader checks the immutable specification, history manifest,
inventory digests and recomputed counts. It keeps independent public
comparisons separate from the primary driver test. An explicit
encryption API or server control has its own result under
`separateControl`. Even a passing control leaves the original
prerequisites and the gated status in force.

## Reproduce the current result

Run the [independent selections](../completion.md#iteration) on one
frozen revision. Keep all reports under the same target directory.
Then run the following command.

```sh
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh reference-report >reference.json
```

The auditor reads only `mongodb` and `driver-model` reports. It requires
all current suite selections and uses the most recent complete selection
for each, including failed runs. A focused run cannot replace a full
selection. The complete manifest, harness identity, pinned MongoDB
binaries, preflight driver version, per-program digests, schedule,
failure positions, passing rule counts and secondary checks must agree.
The output omits local paths, raw messages and credential-bearing data.
Successful report generation means the evidence reconciled. Check the
per-suite verdicts, failed histories, unchecked steps and source
decisions before making any claim about behavior.

A failed step marked `continued` still fails its history. The auditor
checks that the frozen schedule permits the remaining observations.
The [sync source window](../interface.md#requesting-the-primary-as-a-sync-source)
requires a complete interim response, at least 30,000 elapsed milliseconds
and a positive poll count. An ordinary network timeout cannot authorize
continuation. A failed commit counter after a successful retry can leave
the original readbacks independent of the sample. The exact history,
step and remaining operations must match in each case.

For [disabled chaining](../interface.md#secondary-to-secondary-replication),
a complete first status showing the requested secondary or no source
can leave a later convergence check independent. Preserve the source
category on the failure. For a subsequent convergence timeout require
the same bounded observation data as for ordinary primary selection.
For [monitor recovery](../mongo80/pool_recovery.py) the counter-only
failure class requires both cumulative counts and all applicable
pool clear counts. The auditor rechecks those against the program.

For revisions with [conditional reply checks](../README.md#reply-conditions),
the auditor requires one `optionalReplies` observation for each such
field on a confirmed step. Totals group by source, wire command and
path. `checks` counts replies, `empty` counts replies with zero eligible
parents, `parents` counts eligible documents and `present` counts those
with the field. Interpret a missing field only relative to the eligible
parent count. These observations carry no separate passing credit.
