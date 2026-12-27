# MongoDB 8.0 progress on 2026-12-20

> Historical handoff. Commits `9e4427641`, `b0ec59f41` and `f053e95be`
> preserved the open changes on `origin/feature/mongodb-8`. Continue under
> the [specification roadmap](mongodb-8-roadmap.md). Prior test results
> describe this checkpoint only.

The goal is paused at the user's request. Work is in the isolated
`mako-mongodb-8` worktree on `feature/mongodb-8`. The branch has 369
commits since `c4c84df1e`, with `2021075ce` at its tip. There are staged
and unstaged changes. The test containers have stopped.

## What works

- The Rust server handles BSON, MongoDB handshakes, OP_MSG, cursors,
  compression, SCRAM, opt-in authorization, TLS and X.509. Official
  PyMongo and Node clients exercise these paths.
- Mako STO and RocksDB provide transactional document storage, persistent
  catalog and indexes, recovery, CRUD, bulk writes and query execution.
  The alternate in-memory backend runs the same command code. Captured
  replies from MongoDB can be replayed without starting a persistent database.
- Query and aggregation work includes joins, windows, grouping, expressions,
  views, collation, schema validation, text, geo, time series, capped
  collections and selected query planning and explain behavior.
- Sessions, retryable writes, single-member transactions, change streams,
  and fixed local Raft groups have working test coverage. Three-process
  runs exercise election, failover, backup locks, checkpoint installation
  and rejoin. The router supports a single embedded config shard, chunk
  administration, zones and shard key changes.

## Scope and evidence

| Source | Direct command names out of 287 | Router names out of 169 |
| --- | ---: | ---: |
| Committed tip | 136 | 150 |
| Staged changes | 143 | 156 |
| Including dbCheck | 144 | 156 |
| Working copy including unfinished waitForFailPoint | 145 | 157 |

These counts measure command discovery. The lists include internal commands
and overlap across endpoints. The [inventory](../../tests/mongodb/compatibility.json)
tracks 181 partial command entries and one out-of-scope entry. It also tracks
32 query operators, 22 update operators, four projection operators, 48
aggregation stages, 153 expressions and 23 group accumulators, all partial.
The [command lists](../../tests/mongodb/command_discovery.json) and the
[staged plan](mongodb-8-plan.md) detail the gaps. Earlier sections of the
plan describe the state at individual milestones.

The completed resharding build with SHA-256 prefix `9572aa33982457dc`
passed 2,296,271 Python comparisons and 110 Node scenarios across 107
scripts against MongoDB 8.0.38, PyMongo 4.18.0 and the Node driver 7.7.0.
That result predates the current working copy. Later focused runs passed
1,606 single-member and 560 three-voter comparisons on `8475e1d0`, plus
7,841 router comparisons on `dac28120`. The dbCheck test set passed 795
request cases and 328 health-record comparisons. The inventory records
known reference defects. Where an upstream operation could crash or damage
data, the implementation favors preserving data and returning an error.

## Work awaiting verification

- The staged tree covers version reporting, placement history, time-series
  test stability and disabled Community commands. Its checkpoint stopped
  after 1,040 native tests while the broader comparisons were in progress.
  Four additional integration runs stopped before completion. Their logs
  and saved groups remain under `/var/tmp/mako-mongodb8-target/staged`.
- Unstaged dbCheck work includes scans, health records, replica verification,
  access checks and cancellation. More coverage is needed for concurrent
  DDL, queue scheduling, BSON and collation edge cases, diagnostics near
  size limits, corruption and oplog rollover.
- The initial waitForFailPoint build matched 918 member and 258 router
  names. The last changes to duplicate-field handling, currentOp namespaces
  and router killOp replies still need a build and replay. Two reference
  captures of 212 cases matched. The fixture still needs registration
  and the command inventory still needs its entry.
- Source-only backup patches, the reference capture and tree identifiers
  are in `/var/tmp/mako-mongodb8-target/pause-20261220-1705`. The live
  worktree retains all changes. No patch application is needed to resume.

## Major remaining work

1. Add true multi-shard placement, remote ownership and routing, distributed
   and prepared transactions, and recovery across shards.
2. Extend replica deployment beyond fixed loopback membership, including
   secure cross-host transport, reconfiguration, initial sync and rollback.
3. Complete remaining diagnostic, configuration, maintenance and internal
   commands, including an explicit scope decision for MongoDB-specific
   internal operations. Audit options, operators, error ordering, BSON,
   indexing, planner behavior, authorization and wire compatibility.
4. Finish the release comparisons on the final source, then repeat the
   upgrade, fault, load, resource and security checks before deployment.

See the [development and test guide](../../crates/mako-mongodb/README.md)
for the in-memory and durable test flows. The server is still intended for
trusted development environments.
