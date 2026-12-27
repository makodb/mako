# Reference validation for MongoDB 8.0 core V1

The [V1 specification](../../v1/README.md) covers 142 application behaviors
on six local profiles. All required checks passed on MongoDB Community
8.0.38 and libmongoc 2.6.1. The [combined report](reference.json) records
the raw server, C client and deployment evidence from a single selection.
The [release audit](audit.json) records the reconciled verdict and full
SHA-256 digests. This release makes no claim about Mako.

## What passed

| Area | Behaviors | Histories | Required positions |
|---|---:|---:|---:|
| [Exchange](../../v1/exchange.md) | 51/51 | 380 | 2,397 |
| [Semantics](../../v1/semantics.md) | 54/54 | 403 | 2,673 |
| [Recovery](../../v1/recovery.md) | 37/37 | 130 | 1,501 |
| Unique application histories | 142/142 | 909 | 6,543 |
| Deployment setup | | 10 | 94 |
| Complete run | | 919/919 | 6,637/6,637 |

All 679 application clauses and five additional setup clauses have primary
evidence. Shared histories contribute once to the total. The 3,300 C
call positions include driver-local checks, dispatched requests, monitored
events and results. A call can send zero or more commands. The remainder
are 3,337 raw positions. No required position was missed, blocked, skipped
or credited through a different prediction.

| Profile in the register | Histories passed | Raw positions passed | C positions passed |
|---|---:|---:|---:|
| `standalone` | 761 | 2,594 | 2,287 |
| `secure` | 3 | 1 | 37 |
| `auth-standalone` | 22 | 0 | 22 |
| `replica` | 102 | 554 | 819 |
| `session-store` | 16 | 162 | 0 |
| `test-replica` | 15 | 26 | 135 |

## Revisions and decisions

The [initial report](initial.json) is for
`80c27fc373914e4d0c5468432ff7a2ccb9a3e1be`. Its SHA-256 is
`94901c8ecc41d363ad3a5803b39d270c7bfe16080518fcf98c896f003425d151`.
The complete first selection passed 6,601 primary checks, with 16
different supplementary predictions out of 17. The authority decisions
were reviewed and committed before the release run. No history was
removed or reclassified. The [five added cases](../../v1/semantics.md#selection-history)
check a promised default and three additional driver paths. They account
for 36 positions. Clarifying the evidence on the exact-limit rule changed
its history digests without changing the expected replies.

The broader audit returns `public-difference` because it reports the
independent predictions as well. V1 requires every designated primary
predicate. The [decision register](../../v1/decisions.json) names each
competing predicate and the source interpretation that controls its
position. A missing comparison or a rule without a decision blocks the
release. The original comparison results remain separate.

| Competing rule | Matches | V1 requirement |
|---|---:|---|
| `cursor.full_limit` | 0/3 | `cursor.limit_exhaust` requires a terminal zero for the ordered `_id` cases below. |
| `client.cursor_adjusted` | 0/2 | `client.cursor_limit` preserves both supplied equal values on the first C command. |
| `client.limit_open` | 0/2 | `client.limit_batches` ties each continuation to its actual prior handle and ends at zero. |
| `client.setter_mapping` | 1/3 | `client.setter_find` preserves explicit zero and treats a negative limit as a single batch. The omitted values control satisfies both. |
| `client.crud_sort_item` | 0/1 | `client.crud_many_sort` requires the server command failure to appear in the raw error replies. |
| `session.refresh_missing` | 0/4 | `session.refresh_visible` requires the refreshed UUID in both the cache and synchronized store. |
| `txn.catalog_automatic` | 0/2 | `txn.catalog_attribution` checks the optional field's type and actual catalog visibility. V1 leaves statement attribution unspecified. |

The [C source analysis](../../v1/exchange.md#source-decisions-for-overlapping-predictions)
and [session and transaction decisions](../../v1/recovery.md#m5-source-decisions-and-limits)
give the source paths and controls. The [driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/find_getmore_killcursors_commands/find_getmore_killcursors_commands.md#L112-L116)
predicts an open handle at an exact boundary. For V1, terminal zero is
an **inference limited to the registered ordered scans**. The
[8.0 explanation of end-of-stream](https://www.mongodb.com/docs/v8.0/reference/explain-results/#mongodb-data-explain.executionStats.executionStages.isEOF)
describes how a limit can exhaust the result even with index keys left.
The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/find/find_getmore_cmd.js#L41-L81)
cover underfilled controls. They leave the exact boundary open. The
[public issue's fourth scenario](https://jira.mongodb.org/browse/SERVER-108846)
corroborates the distinction between index order and a blocking sort on
8.0.12. V1 fixes the request and response on 8.0.38 without requiring an
implementation to use a particular query plan. No conclusion follows for
a blocking sort, a router, other execution plans or later versions.

## Reproduction

Use the repository build container with the verified cache. The frozen
input revision is `c408abca5ab2d99edb974bd8ae614b63148df9d2`. The
publication commit adds reports and documentation. Check out the
publication commit to inspect or replay the attached report. The
[harness](../../../../../tests/mongodb/contract/core_v1.py) checks the
identities of the contract and the runner independently of Git.

Run the following inside the container from the repository root. The
first two checks each reproduce 2,811 documents, inventory tables and
C source citations. The two manifest exports must agree on all 23,895
broad-contract histories. The selected histories are a subset.

```sh
set -eu
spec=spec/mongodb/8.0
runner=scripts/test_mongodb.sh
work=$(mktemp -d)
for seed in 729 932
do
    PYTHONHASHSEED=$seed bash "$runner" sources --offline > "$work/sources-$seed"
done
cmp "$work/sources-729" "$work/sources-932"
PYTHONHASHSEED=729 bash "$runner" export --bundle "$work/first"
PYTHONHASHSEED=932 bash "$runner" export --manifest > "$work/second"
cmp "$work/first/histories.sha256" "$work/second"
cmp "$work/second" "$spec/histories.sha256"
bash "$runner" core-v1 > "$work/register.json"
cmp "$work/register.json" "$spec/v1/register.json"
evidence=$spec/validation/core-v1
bash "$runner" core-v1 --report "$evidence/reference.json" > "$work/audit.json"
cmp "$work/audit.json" "$evidence/audit.json"
```

For a new run, use the same pinned cache or omit `--offline` to populate
it. From the host the equivalent entry point is
`scripts/mongodb_container.sh bash scripts/test_mongodb.sh`. The deployment
command includes all 4,187 offline tests and audits the exact file saved by
the runner. It prints a path under `/mako-target/mongodb-spec/reports/mongodb/`.

```sh
bash scripts/test_mongodb.sh run mongodb --suite core-v1 --offline --audit-report
```

The generic runner reports exit 3 for a public difference. That code
alone cannot establish a V1 verdict. Use the printed report path in
`bash scripts/test_mongodb.sh core-v1 --report REPORT.json`. Check the
resolved V1 result and inspect any changes to the separate comparison
counts. A fresh report has its own times and digest.

## Remaining scope

This audit includes no optional suite. GridFS and `filemd5`, other
topologies, additional administration and managed features stay outside
V1. The [previous full audit](../reviewed-checkpoint.md) tracks gaps
outside this release and has a different denominator. This run does not
close those gaps. The [scope register](../../v1/register.json) and
[executable rules](../../rules.json) are the basis for a future, independent
implementation check.
