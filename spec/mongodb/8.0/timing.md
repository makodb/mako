# MongoDB validation time through December 26, 2026

The first specification commit (`4debabeb9d`) was at 17:41 UTC on
December 20. The first phase through `44b526e77f` took 48h 40m of
calendar time and included work on both implementations. The interval
between that commit and the next milestone was 9h 38m, with less
than two minutes of recorded validation. The MongoDB-only milestone
(`8f27cfbc8b`) starts the window below. It ends at 17:22 UTC
on December 25. Across all 119h 41m, 7,374 reports covered an
estimated 57h 12m. This includes earlier work on other targets.

## MongoDB-only window

The 61h 23m window intersects 2,772 MongoDB and 2,085 private driver
reports. Of the 60 broad selections, 59 began in the window and one
began 81 seconds before it. Including the overlapping part of that
run matters when adding the intervals. No Mako reports overlap this
window.

| Activity in priority order | Additional wall time |
|---|---:|
| Broad MongoDB runs | 34h 25m |
| Other MongoDB selections | 4h 21m |
| Private C driver checks and their shared preparation | 47m |
| Offline checks | 3h 14m |
| Contract compilation and test discovery | 1h 22m |
| **Covered by at least one reported phase** | **44h 09m** |
| No measured phase | 17h 14m |

The final 24 hours included 29 broad MongoDB runs. They occupied
18h 53m with a median individual duration of 39m 07s. Repeating
the entire deployment matrix had the largest measured cost.
Use focused suites between milestones, share the offline pass with
`--also-suite`, and export the manifest and matrix together.

## Reproduction

Run from a checkout with access to the original local report directory.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh timings \
  --since 2026-12-23T03:59:23Z --until 2026-12-25T17:22:00Z \
  --saved-by 2026-12-25T17:22:00Z
```

To reproduce the last day, omit `--since`. Use
`--since 2026-12-20T17:41:28Z` for the full period. The command
reads reports without displaying requests, replies or failures.
It sums time intervals once across simultaneous jobs, clips them at
the window boundaries, and treats multiple selections sharing one
offline gate or one driver build as sharing its cost. A broad run is
a full MongoDB `all` selection. For historical reports without a
whole-suite marker the archive has a clear separation between runs
with at least 1,000 distinct histories and individual case runs.

These durations are estimates. Earlier reports record the suite
timestamp and duration but lack separate timestamps for deployment,
selection and driver setup. Charge the live duration from the recorded
timestamp. Place the shared preparation immediately before the earliest
selection with the same contract digest, harness digest and preparation
durations. Equal durations can coincide. New reports include explicit
phase starts to reduce this uncertainty. Daily counts of intersecting
reports can overlap.

Time spent writing or debugging can overlap a measured interval.
Unrecorded setup, interrupted runs, source research and idle time cannot
be separated from these reports. The table cannot establish total
labor or time spent waiting.

## Two six-hour windows after changing the test schedule

The two windows on December 25 use the same archive cutoff,
23:22 UTC. The first window includes the beginning of the run
that was still in flight at the earlier cutoff in the first table.
Count each wall-clock second only once within a column. Durations
are rounded to seconds.

| Measured activity, in priority order | 11:22 to 17:22 UTC | 17:22 to 23:22 UTC |
| --- | ---: | ---: |
| Full MongoDB selections | 5h 25m 30s | 57m 46s |
| Other MongoDB selections | 9m 06s | 1h 22m 02s |
| Private driver | 7m 08s | 4m 37s |
| Selection and adapter setup recorded separately | 0s | 9m 28s |
| Offline tests | 10m 25s | 42m 01s |
| Contract compilation and test discovery | 48s | 32m 04s |
| **Covered by a recorded phase** | **5h 52m 57s** | **3h 47m 59s** |
| No recorded phase | 7m 03s | 2h 12m 01s |

Nine broad runs intersected the first window. One crossed 17:22 and
only one new full run started in the second window. That run took
40m 33s. Focused runs and the [full batch](#a-complete-mongodb-batch)
account for the other MongoDB selections in the second window. The
reduction in overlap also makes the additional cost of preparation
more visible. Earlier reports lack a separate setup timer.

These measurements include concurrent development. The archive
cannot distinguish active editing from waiting. Standalone exports,
unsaved trials and invocations that stopped before writing a report
can occupy some of the unmeasured time. The change in work mix
precludes interpreting the difference as a speedup per test.

To reproduce, use `--saved-by 2026-12-25T23:22:00Z` with the
[timing command](#reproduction) for both windows. Set the endpoints
to 11:22, 17:22 and 23:22 UTC on December 25.

## Focused C driver checks

On December 25 two runs of the same 174 library programs used
contract `c256282651a73fd1`. Both retained the same adapter digest,
program digests, calls, reviews and verdicts. The first run used
the full contract preparation, the second prepared the private
driver checks only.

| Seconds | Full preparation | Private preparation |
| --- | ---: | ---: |
| Shared preparation | 75.533 | 8.788 |
| Library run including preparation | 77.992 | 11.827 |
| Whole shell invocation | 86.47 | 15.44 |

Report IDs are `e77a3ad25e214f21a3f99b675d5a1dce` and
`c6ca771b72564d31a9bfdd5fe9b22ebb`. This measures one pair on
the same host. Use `driver-model --suite library` for that scope.
Named private suites can share one preparation with `--also-suite`.
Full runs still compile the server histories. These savings apply
to private C development and do not reduce server replay time.

## Reusing planned coverage

Three runs on December 25 used contract `257ce2ac91658526`, the same
MongoDB binary and the same libmongoc adapter. All 14 history hashes,
449 live call verdicts and per-rule passage counts matched. The
second and third runs added two tests for the lifetime of the shared
coverage report and the isolation of each view.

| Seconds | Original | Shared report | Shared report with deferred cycle scans |
|---|---:|---:|---:|
| Preparation including any shared report | 66.281 | 136.994 | 86.766 |
| Offline tests | 156.140 | 71.276 | 52.833 |
| Both live suites | 5.281 | 2.529 | 2.400 |
| Shell invocation including other overhead | 247.714 | 226.760 | 162.109 |

The final invocation was 35% shorter than the first. CPU contention
and startup times vary. These measurements include the complete
offline gate. They exclude manifest generation and independent
report replay. The command was

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline \
  --suite message-sections --also-suite compression-client
```

The first reports were `0aab6256ce4f44fe9369fbe123106b51` and
`e8832e0b8788428ea32a7dcc4ba564e1`. The final pair were
`d579af24e37f45e2956415d37575baf2` and `21392c6bf9ef483aa3e0f8bd3d3b493d`.
Only the expected coverage tables are shared during one offline pass.
Each reader gets its own copy. The caller's garbage collector setting
is restored before workers start. No client, deployment or execution
result crosses the boundary between tests.

## Sharing startup across catalog checks

Two December 25 runs used the same MongoDB, mongos and C adapter
binaries. The same 16 collection probes opened a new C client for
each history. Their history hashes, eight successes, eight differences,
and all eight alternate predictions matched across schedules.

| Contract | Private deployments | Setup steps | Probe steps | Live seconds including startup |
|---|---:|---:|---:|---:|
| `fdda19b115558dbe` | 16 | 152 | 16 | 112.137 |
| `5254ebc6d28aac29` | 3 | 30 | 16 | 28.246 |

The revised schedule saved 83.891 seconds (74.8%) in this pair of
measurements. It reused one standalone, one three-voter replica set
and one sharded deployment. The primary and direct secondary checks
share voters. Reject overlapping database names before starting any
group and admit only the fixed catalog probes. A test that installs a
fault or changes a setting stays isolated. The timing excludes
compilation and offline checks. It cannot predict savings on other
suites or the complete batch.

Reproduce the comparison at `bb647fc275` and `a141c08e7f` with
`run mongodb --offline --suite enumerate-collections`. Compare
`secondsIncludingStartup`, `deploymentTimes`, `historySHA256`,
`failures` and `publishedChecks` from the two fresh reports. Ignore
execution order across deployments.

## Immediate report audit

For a development batch on contract `c6b5c59250a4437b` the following
command took 244.4 seconds, including compilation, 3,659 offline tests,
three live deployments or groups of deployments, and three audits.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline \
  --suite compression-ping --also-suite enumerate-collections \
  --also-suite message-sections --audit-report
```

The command returned status 1. It reproduced the independent
compression disagreement, the eight collection differences and a clean
wire suite. The additional check of the same three files in a fresh
process took 85 seconds and produced the same verdicts. This is the
cost of an extra verification pass. The new path still verifies the
full manifest in its parent process. Use the separate release audit for
combined findings across suites and different observers.

## Indexing declaration evidence

The compiler walks request and reply patterns to validate references
to earlier values. The coverage report also looks for every declared
field in the scheduled requests and replies. The [field index](../../../tests/mongodb/contract/declaration_coverage.py)
groups candidate observations by top-level name. A declared absence
still counts. Wrapped alternatives and wildcard roots still go
through the general matcher. The [compiler](../../../tests/mongodb/contract/contract.py)
reuses dataclass field names within a process and skips literal children
when walking references. Values are read on every visit.

Compare the original, changed, changed and original functions in that
order on one compilation of `69cbf9fa52`. Each row below is one
four-pass experiment. Times are wall seconds on a shared machine.

| Operation | Original | Changed | Mean reduction |
|---|---:|---:|---:|
| Full planned coverage | 37.085, 29.180 | 27.937, 25.205 | 20% |
| Scanning requests and replies for handles | 4.460, 4.475 | 2.623, 2.642 | 41% |

For coverage, run `contract.coverage(details=True)` with the same
cycle collection policy as the offline tests. The four unsorted
compact JSON encodings contained 3,152,786 bytes apiece and had
the same SHA-256 prefix `69ca2c7c6a2ed488`. The second experiment
walked 134,255 positions in 15,600 histories from the default and
private deployment suites. It compared the positions and terms of
49,638 references or bindings and the same 15 diagnostics for cases
requiring special outer predicates. Normal validation checks those
cases with their specialized predicates. The four result digests
agreed at `ef572bfe17d01ea5`.

Neither measurement includes server startup. The scans overlap other
phases in an ordinary run, so the percentages cannot be added or
applied to the entire batch.

## Exporting coverage while producing the manifest

For contract `287740b0d3571298` run `export --bundle` on two copies
of the same input in parallel. One used the serial exporter in
[`167e611574`](https://github.com/makodb/mako/commit/167e611574).
The other compiled the suite once, then forked a single child to
publish the manifest while the parent computed coverage. The new
version also defers cyclic collection until both bounded traversals
finish. Compare files with `cmp` against each other and the installed
files. Repeat in reverse launch order with a new hash seed.

| Python hash seed | Launched first | Serial seconds | Overlapped seconds |
|---|---|---:|---:|
| 729 | Serial | 93.659 | 80.505 |
| 932 | Overlapped | 111.041 | 84.616 |

All four manifests contained 21,302 entries and had SHA-256 prefix
`7c759ba129d0cb81`. All four coverage matrices matched
`ce81007df9445bd9`. An earlier development run correctly stopped
when the test files changed during the export and supplied no
measurement. On this shared host mean wall time fell from 102.350
to 82.561 seconds (19%). The measurements include the two changes
together and depend on load. A single available CPU retains serial
operation. Independent reproduction and offline validation still
use fresh processes.

## A complete MongoDB batch

The [driver prose audit](validation/README.md#driver-prose-and-dns-deployments)
used a frozen checkout of `6699c1660c`. The December 25 batch
started at 19:09 UTC, after the historical window above.
It included the main suite, 26 supplemental suites and one focused
SOCKS selection. The audit excludes that last duplicate selection.

| Part of the invocation | Seconds |
| --- | ---: |
| Compilation and discovery | 67.326 |
| 3,571 offline checks | 179.261 |
| Main MongoDB suite | 2,433.016 |
| Queryable encryption | 663.597 |
| Driver helpers | 576.882 |
| Preset resharding | 305.107 |
| Chained replication | 271.287 |
| Other 23 selections | 1,089.462 |
| Remaining setup, orchestration and shutdown | 237.251 |
| **Total** | **5,823.189** |

The 45 private C selections ran alongside this batch. Their
separate invocation took 175.295 seconds. Reconciliation and
isolated repeats have their own durations.

The 1,224 deployment groups in the main run used a combined
16,290 seconds because independent groups run in parallel.
The 23 groups that took over five minutes used 10,133 seconds.
The three longest were `dedicated_load_move_restart` (1,238 s),
`dedicated_auto_complete` (1,205 s) and `dedicated_load_move`
(1,204 s). They check live cluster transitions. The manual gives
[moveCollection](https://www.mongodb.com/docs/v8.0/reference/command/moveCollection/)
a five-minute minimum and sets
[orphanCleanupDelaySecs](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.orphanCleanupDelaySecs)
to 900 seconds by default. A group can include several waits.
These are end-to-end group measurements. They do not identify
the exact time spent in any single command.

Use the [configured cleanup checks](interface.md#automatic-evacuation-of-one-range)
when debugging the shorter delay. Retain the default schedules
in the full run.

## December 26 full run

The [discovery audit](validation/README.md#discovery-and-driver-programs)
at `7d8cd2afcc` ran from 00:45 to 02:19 UTC on December 26. This
time the invocation included exactly the 27 MongoDB selections.

| Part of the invocation | Seconds |
|---|---:|
| Compilation and discovery | 99.066 |
| 3,733 offline checks | 54.285 |
| Main MongoDB suite | 2,354.009 |
| Queryable encryption | 656.336 |
| Driver helpers | 693.089 |
| Preset resharding | 303.436 |
| Chained replication | 270.178 |
| Other 22 selections | 995.798 |
| Remaining setup, orchestration and shutdown | 207.193 |
| **Total** | **5,633.390** |

The 45 private C selections took 165.760 seconds in parallel.
Do not add this to the total. The later report verification
and writing of the specification are separate.

Of the main run's 1,226 deployment groups, 23 took over five
minutes each. Those 12 router and 11 two-shard groups accounted
for 10,116 of 15,614 seconds of combined work. The longest three
again involved data movement and cleanup on two shards. The groups
overlap in time. The main suite took 39 minutes 14 seconds on
the clock. Continue to use focused selections between full audits.

## Two twelve-hour windows around the change in test schedule

Use 17:22 UTC on December 25 as the boundary. Both columns use the
same cutoff for saved reports, 05:40 UTC on December 26. This includes
the part of the 04:45 full run before 05:22, even though the main
selection saved its report later. Count intersecting selections and
clip each interval at both ends. As above, each row adds only the
time outside the rows above it. Round each result to the nearest second.

| Measured activity | Dec 25, 05:22 to 17:22 | Dec 25, 17:22 to Dec 26, 05:22 |
|---|---:|---:|
| Full MongoDB selections | 10h 53m 47s | 2h 11m 20s |
| Other MongoDB selections | 34m 43s | 2h 21m 38s |
| Private C driver | 7m 08s | 10m 04s |
| Selection and adapter setup recorded separately | 0s | 20m 07s |
| Offline tests | 16m 26s | 1h 11m 31s |
| Contract compilation and test discovery | 53s | 1h 13m 42s |
| **Covered by a recorded phase** | **11h 52m 57s** | **7h 28m 23s** |
| No recorded phase | 7m 03s | 4h 31m 37s |

The first window intersects 18 full selections and the second four.
Median selection duration rose from 39m 06s to 40m 23s. Repeating
the full selection less often reduced its share by 8h 42m 27s (80%).
After including focused validations and preparation, 4h 24m 34s less
time overlapped at least one recorded phase (37%). Source review and
writing continued while checks ran. These figures cannot establish
how long the author waited or the change in total development time.

The first column uses 1,514 reports with some inferred timestamps.
The second uses 435 reports, 26 with inferred timestamps. The newer
reports measure adapter setup separately. Phases also overlap more
often in the first window. A larger contribution from compilation
in the second column does not imply slower individual builds.

```sh
for window in 2026-12-25T05:22:00Z,2026-12-25T17:22:00Z \
              2026-12-25T17:22:00Z,2026-12-26T05:22:00Z
do
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh timings \
    --since "${window%,*}" --until "${window#*,}" --saved-by 2026-12-26T05:40:00Z
done
```

## December 26 argument and option audit

The [argument and option audit](validation/README.md#crud-arguments-and-option-controls)
at `076f0d98e9` ran from 04:45 to 06:22 UTC. The MongoDB command
took 97 minutes 36 seconds including startup. Its 29 selections
shared preparation and offline tests. The 45 private driver selections
took 139.474 seconds in parallel.

| Part of the MongoDB invocation | Seconds |
|---|---:|
| Compilation and test discovery | 77.552 |
| 3,848 offline checks | 50.004 |
| Main MongoDB suite | 2,460.349 |
| Driver helpers | 664.633 |
| Queryable encryption | 633.994 |
| Preset resharding | 305.178 |
| Chained replication | 266.372 |
| Other 24 selections | 1,099.355 |
| Remaining startup, orchestration and shutdown | 298.112 |
| **Total** | **5,855.549** |

Just 23 of the main suite's 1,248 deployment groups each ran over
five minutes. These 12 router and 11 two-shard groups used 10,131
of 16,313 combined group seconds (62%). The three longest groups
involved a transition to a dedicated config server, including data
movement and restart variants. Parallel group time exceeds elapsed
time. The main suite took 41 minutes on the clock. Report verification
and source review are separate. The next optimization target is the
frequency of these deployment runs between changes to their inputs.

## December 26 interface and driver review audit

The [interface audit](validation/README.md#interface-and-driver-review)
on `debb88f6ab` started at 08:50 UTC and ended at 10:27 UTC.
MongoDB used 97 minutes 28 seconds. The 51 private C selections
used 157.639 seconds in parallel. Adding the two would double-count
their overlap. Report reconciliation took another 174.778 seconds.

| Part of the MongoDB invocation | Seconds |
|---|---:|
| Compilation and test discovery | 78.105 |
| 3,937 offline checks | 51.352 |
| Main MongoDB suite | 2,479.536 |
| Driver helpers | 668.919 |
| Queryable encryption | 651.135 |
| Preset resharding | 305.312 |
| Chained replication | 266.069 |
| Other 24 selections | 1,031.806 |
| Remaining startup, orchestration and shutdown | 315.315 |
| **Total** | **5,847.549** |

Of 1,252 groups in the main suite, 23 ran for more than five
minutes. The 12 router and 11 two-shard groups used 10,122 of 16,406
combined group seconds (61.7%). The three longest each took about
20 minutes and involved moving to a dedicated config server.
These groups ran concurrently. The main suite took 41 minutes
19 seconds on the clock. Keep these transitions in full audits.
For targeted validation give short cleanup cases their own
selection and include the full transition when its behavior changes.

## December 26 monitor audit

The [first invocation](validation/monitors-initial.md#elapsed-time)
on `b1e42006ed` ran 106 minutes 14 seconds. A shared resolver
interfered with replica startup in the driver helper selection.
The repeat ran that selection alone with a container task limit of
928, for which this revision selects zero background workers.
Across 702 deployments the serial selection took 1,538.344 seconds
including startup, compared with 1,212.517 seconds under concurrency.
The serial invocation included preparation, the same 4,032 offline
checks and replay, for a total of 28 minutes 48 seconds.

It ran from 13:10 to 13:39 UTC, overlapping the end of the first
invocation. The [combined audit](validation/README.md#monitors-and-credential-lifetimes)
required a further 152.204 seconds of reconciliation. Using the
original 79 other selections avoids repeating the 40-minute main
suite. The [scheduler change](https://github.com/makodb/mako/commit/930f03b7b61738a3879e9d0e1348e7b91cd3e317)
in the later draft isolates operations that temporarily affect
the whole test process.

## December 26 parallel audit

Four independent containers ran the [same revision](validation/reviewed-checkpoint.md)
at `fa08d58a93`. They shared the verified artifacts. Each had its
own processes, sockets, temporary directories and deployment state.
All three MongoDB commands compiled the contract and ran the full
4,153-test offline gate. Use the elapsed time of the longest run
when comparing wall times. The invocations overlap.

| Selection | Start UTC | Preparation in seconds | Offline tests in seconds | Elapsed |
|---|---|---:|---:|---:|
| MongoDB default | 14:27:37 | 78.259 | 54.956 | 44m 4.725s |
| Seven MongoDB selections from failpoints through driver helpers | 14:30:05 | 80.344 | 52.947 | 27m 31.334s |
| Other 21 MongoDB selections | 14:30:58 | 79.614 | 54.070 | 26m 46.380s |
| All 51 private C selections | 14:27:43 | 67.220 | Separate | 2m 34.864s |

The earlier [monitor invocation](#december-26-monitor-audit)
took 106m 14s before its extra driver repeat. The new schedule took
44m 4.725s before reconciliation, roughly 58.5% less time. This
is a comparison of successive drafts, including updates to the
tests, workload and scheduler. It cannot isolate the effect of any
single change. The reconciliation took 150.690 seconds and verified
the SHA-256 of all 80 selected reports. The extra focused repeat
of three driver suites took 5m 16.530s in a separate container.
None of its results replaces a selected report.

### Cost of short runs

At `64a90dbf7c` the three sampling selections took 185.619 seconds
in one invocation. Preparation and test discovery used 79.873
seconds, the offline tests used 55.958 and the three live checks
used 9.630. The remaining 40.158 seconds include manifest
verification, building adapters, replay and process overhead.
The command does not separate those costs. In the driver-only run
at `f818283798`, 30 private programs with 254 calls took 10.735
seconds including 7.339 seconds of preparation. The live aggregate
stream controls on the same revision took 3.130 seconds within a
169.537-second invocation.

For local changes run just the [related modules](README.md#quick-offline-iteration)
first. Group focused live selections in one invocation. Reserve the full set
of selections for a new frozen checkpoint or a shared change.

## Reading historical checks

The comparison tools read the root specification and its Python
model at a Git revision. Excluding `inventory` and `validation`
from that archive cut the input from 167,280,640 to 13,496,320 bytes
at `7d8cd2afcc`. Each of the 802 selected files had the same SHA-256
in both archives. The median time to extract and hash those files
fell from 0.831 to 0.333 seconds in three interleaved trials per
method. The tools still fetch individual inventories by their
committed path and verify their digests. This change affects only
analysis of a saved audit.
