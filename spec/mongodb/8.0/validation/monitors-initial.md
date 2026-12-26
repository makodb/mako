# Monitor audit, first run

The [first-run report](monitors-initial.json) keeps all 80 original
selections, including 12 startup failures. On December 26 the MongoDB
invocation ran from 11:32 to 13:19 UTC. All 4,032 offline checks passed.
This report uses MongoDB Community 8.0.38 and libmongoc 2.6.1 at
[`b1e42006ed`](https://github.com/makodb/mako/tree/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0).
The contract digest starts with `16fcd8b9706badfd`, the harness digest
with `996ed514ecbbdb62`. There are 23,542 unique histories.

The [reconciled audit](README.md#monitors-and-credential-lifetimes)
uses a complete serial repeat of the driver helper selection and
retains the other 79 reports. The figures below are the original run.

## Rule evidence

Each row counts rules once. A rule passes in full only if every scheduled
site passed. This includes independent predictions, some deliberately
incompatible with the primary obligation.

| Layer | All | Some | None | Total |
|---|---:|---:|---:|---:|
| Wire | 24 | 3 | 0 | 27 |
| Server | 2,969 | 172 | 134 | 3,275 |
| Client | 2,183 | 120 | 166 | 2,469 |
| **All** | **5,176** | **295** | **300** | **5,771** |

Of 595 rules without full evidence, 361 lost credit on primary steps,
179 on independent observations and 55 on private programs. The three
groups are disjoint at this revision. The report records 9,400 missed
occurrences and the first affected location for each rule.

The 89.7% rate measures written rules. The frozen source review has 357
entries with cases, 394 partial, 35 disputed and 35 open. A further 217
cover design, context or another version. [Current review](../driver-review.md)
counts can change independently.

## Observations

| Selection | Steps | Passed | Different | Blocked |
|---|---:|---:|---:|---:|
| Main | 143,079 | 142,112 | 967 | 0 |
| Driver helpers | 4,846 | 4,689 | 97 | 60 |
| Other 27 selections | 17,710 | 17,695 | 15 | 0 |
| **All MongoDB** | **165,635** | **164,496** | **1,079** | **60** |

Of 642 first differences, 492 matched a separate prediction, 40
matched neither and 110 had no second verdict. There were 437 later
differences. The runner checked 2,867 independent predictions and
1,351 matched. In `timeout_router_client`, the helper timed out outside
the measured operation, leaving the independent
`client.timeout_end_suppress` comparison unchecked.

Of 4,950 private C programs, 4,704 passed. Their 17,731 calls included
17,394 matches, 236 differences, 10 peer interruptions and 91 calls
blocked by missing URI handles. Across both targets the published
assertions include 6,294 matches, nine differences, 2,400 gated sites
and two ignored sites.

## Startup failure and controls

The combined driver selection temporarily replaced the process-wide
resolver while other workers were checking loopback readiness. Twelve
one-voter setups timed out, each leaving four setup steps and one
proxy step without a result. Six DNS rescan cases also detected
lookups outside their fixture. Keep these exceptions in the first run.

Under the same contract and harness the separate `socks-client`
selection passed all 186 steps and `srv-rescans` passed all 28.
Their report IDs are `113521854246436f95cb50135f4f1695` and
`83bdbdb9c872496397c61d8a5bc785ad`. Later
[observer scheduling](https://github.com/makodb/mako/commit/930f03b7b61738a3879e9d0e1348e7b91cd3e317)
isolates the temporary process changes. Its combined run had no
blocked steps. Two proxy cases differed there and both passed in
a separate proxy selection. Those runs cannot change these totals.

## Elapsed time

| Part of MongoDB invocation | Seconds |
|---|---:|
| Compilation and discovery | 77.734 |
| Offline checks | 53.205 |
| Main suite | 2,429.314 |
| Driver helpers | 1,212.517 |
| Queryable encryption | 694.526 |
| Preset resharding | 303.551 |
| Chained replication | 263.208 |
| Other 24 selections | 1,075.693 |
| Remaining startup, orchestration and shutdown | 264.353 |
| **Total** | **6,374.101** |

The 51 private selections took 156.489 seconds concurrently. Report
reconciliation took a further 152.663 seconds. The main suite included
1,252 deployment groups. The 23 groups over five minutes accounted for
10,122 of 16,212 combined group seconds, with the three longest each
taking about 20 minutes during dedicated config server transitions.
Group durations overlap. The main suite took 40 minutes 29 seconds.
