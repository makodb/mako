# MongoDB 8.0 core V1 compatibility layer

[`mako-mongodb`](../../../../crates/mako-mongodb/README.md) implements
the [V1 workflows](../../../../spec/mongodb/8.0/v1/README.md) using the
existing Mako storage interfaces. It accepts MongoDB wire messages and
implements BSON, commands, sessions, cursors and document indexes in the
compatibility crate. The durable process uses STO and RocksDB. The
loopback memory executable uses the same command code with volatile storage.

The [roadmap](../../../../docs/architecture/mongodb-8-roadmap.md) limits
V1 to registered forms of 32 command names across six deployment profiles.
GridFS, multi-member failover, sharding, managed services and exhaustive
option combinations remain outside this release. These checks establish
the registered behaviors. They do not establish production readiness,
throughput guarantees or equivalence on arbitrary requests.

## What changed in the layer

- Greetings validate driver and OS fields, the UTF-8 byte length of the
  application name and the encoded BSON size before using client metadata.
  The SCRAM fixtures use the authenticated TLS listener.
- Ordered index keys handle numeric array positions, fixed components of
  compound keys and ambiguous numeric field names. When positional keys
  lose information, the query path reads documents to check predicates,
  order, distinct values and groups.
- Consecutive eligible standalone `bulkWrite` inserts share the bounded
  insert path. A rolled-back group retries its prepared rows in order,
  preserving IDs, error indices and the ordered prefix. A new primary
  index path appends strictly increasing full keys beyond the current
  maximum under the same transaction as the records and secondary keys.
  The ordinary path still handles overlaps and nonmonotone IDs.
- The controlled commit failure returns `NoSuchTransaction` with code
  251 so the C driver can evaluate the registered retry labels.

The two generated-key driver programs check a single 100,000-operation
batch and a 100,001-operation request split into two batches. Both check
the stored count separately. Their runner watchdog is 300 seconds because
the contract defines no latency target for them. This change
applies only to their socket and process timeouts. The ordinary ten-second
default and specified timeout tests are unchanged.

## Results on December 26, 2026

**The durable executable passed all 142 required behaviors.** There were
no failed, blocked or skipped histories in that run. The checks covered
679 application rules and five additional setup rules. Each run used
libmongoc 2.6.1 for the 3,300 C call positions. Other positions used
the raw protocol. The totals include each scheduled setup.

| Target and original report | Exchange | Semantics | Recovery | Histories | Steps | Audit |
|---|---:|---:|---:|---:|---:|---|
| [Durable](durable.json) | 51/51 | 54/54 | 37/37 | 919/919 | 6,637/6,637 | [Passed](durable-audit.json) |
| [Memory](memory.json) | 51/51 | 53/54 | 35/37 | 912/912 | 6,556/6,556 | [139 applicable](memory-audit.json) |

The memory run excludes six histories that reopen a database and one
associated setup. Only the durable run verifies `semantics.ddl-restart`,
`recovery.restart` and `recovery.session-restart`. It includes collection
renames, validators, hidden indexes, journal and flush persistence, and
session records across restart.

Each original report retains `public-difference`. Three of 17
supplemental predictions matched in each run. The other 14 concerned
cursor limits and continuation, option setters, a sort rejection and
session refresh. The [frozen decisions](../../../../spec/mongodb/8.0/v1/decisions.json)
identify the controlling rule for each prediction. All primary predicates
passed. The V1 verifier checks the presence and location of every
supplemental result. A match cannot compensate for a missing primary step.

### Iteration cost

| Target | Prepare contract | 4,193 offline checks | Live deployments | Whole command |
|---|---:|---:|---:|---:|
| Memory | 83.9 s | 59.7 s | 73.3 s | 4 min 18 s |
| Durable | 82.5 s | 61.0 s | 142.1 s | 5 min 29 s |

The commands ran concurrently with a warm build cache. Totals also
include building the target and driver adapter and checking the report.
The two large insert histories took 84.5 seconds of the durable run.
For local iteration use `bash scripts/test_mongodb.sh units` inside the
build container. The [84 selected tests](../../contract/rust_units.txt)
passed in 3.01 seconds of test execution, excluding compilation. Formatting
and Clippy passed for the compatibility crate.

## Reproduction

The checked debug builds use source commit
`59f4964f97768a69833cd1e950d47879ac53cc44`. The publication commit adds
these reports and documentation. To reproduce the selected Rust tests
and the deployments, use the [repository build container](../../../../scripts/mongodb_container.sh)
with the pinned native libraries, Cargo cache and driver inputs available.
From the repository root, run these commands inside the container.

```sh
set -eu
runner=scripts/test_mongodb.sh
export MAKO_MONGODB_SOURCE_REVISION=59f4964f97768a69833cd1e950d47879ac53cc44
bash "$runner" units
bash "$runner" run memory --offline --suite core-v1
bash "$runner" run durable --offline --suite core-v1
```

Each deployment run checks the source-derived contract offline, builds and copies
a single executable, checks the pinned C library, then runs the selected
histories against isolated local deployments. A history has ordered
requests, predicates and state transitions. A step can bind a value for a
later step in the same history. No MongoDB instance, captured reply or
reference result supplies expectations.

To verify the published reports without starting any database, run these
commands from the publication checkout inside the container.

```sh
set -eu
runner=scripts/test_mongodb.sh
dir=tests/mongodb/validation/core-v1
tmp=$(mktemp -d)
for backend in memory durable
do
    bash "$runner" implementation-v1 "$backend" --report "$dir/$backend.json" > "$tmp/$backend-audit.json"
    diff -u "$dir/$backend-audit.json" "$tmp/$backend-audit.json"
done
```

The [verifier](../../contract/implementation_v1.py) derives the selection
from the register. It checks setup multiplicity, history digests, step and
rule counts, comparisons, driver preflight, offline check counts and the
recorded execution identities. The application source digest covers the
MongoDB crate family’s Rust sources, examples, build scripts and manifests,
plus the workspace manifest and lockfile. Executable digests identify the
builds used on this run. A fresh run can have different executable hashes
and timings. Auditing a saved report checks its accounting without rerunning
the observations.

The specification remains at the digest published in `7d3c4eff60`. The
test runner changed to support application targets. To verify the archived
[MongoDB validation](../../../../spec/mongodb/8.0/validation/core-v1/README.md)
separately, use the runner from that publication commit.
