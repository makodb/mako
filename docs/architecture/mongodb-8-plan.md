# MongoDB 8.0 compatibility plan

> Historical implementation log through checkpoint `f053e95be`. Use the
> [specification roadmap](mongodb-8-roadmap.md) for all new work. The
> comparison and recording procedures below have been retired.

## Goal and completion criteria

Implement MongoDB 8.0 client API compatibility over Mako. This is an active
implementation project, not a claim that the initial server supports MongoDB.
Work starts on `feature/mongodb-8`, based on `c4c84df1e`, in the isolated
`mako-mongodb-8` worktree.

The target includes MongoDB 8.0 Community Server's documented client commands,
options, BSON types, query and update operators, aggregation, indexes, sessions,
transactions, security, and externally visible operational behavior. Atlas-only
services are separate products and are outside the server API target. Internal
replication and topology commands still need an explicit disposition against
Mako's architecture; they must not disappear from the inventory merely because
they are difficult to implement.

Complete support requires an audited command and operator inventory with no
unresolved target gaps, differential tests against an exact MongoDB 8.0 reference
release, official-driver integration tests, and storage, concurrency, restart,
failure, and resource-bound tests. A successful handshake, passing CRUD tests,
or advertised wire version does not establish complete compatibility.

## Implementation decisions

- Add native Rust code under `crates/mako-mongodb` and use the official BSON
  library to preserve BSON values instead of converting through JSON.
- Keep the wire decoder, command dispatcher, query execution, and Mako storage
  adapter separate. Reject malformed input and unsupported options explicitly.
- Initially connect the storage adapter to `sto-rocksdb`, Mako's existing native
  Rust STO and durable RocksDB implementation. This first deployment is local;
  Raft replication and distributed execution remain required later stages.
- Store collection catalog records, documents, and index entries transactionally.
  Preserve exact BSON document content and define type-aware index keys.
- Use `OP_MSG` and the legacy initial handshake required by existing drivers.
  Advertise only implemented topology, session, authentication, and compression
  capabilities. Do not emulate a replica set by inventing successful replies.
- Pin a public MongoDB 8.0 reference release and its artifact digest, plus exact
  driver dependencies. MongoDB 8.0.38 is verified and used by the container suite.
- Run tests in containers as required by `CLAUDE.md`. Keep downloads, data files,
  and build caches outside tracked source files.

## Stages

| Stage | Deliverable | Required evidence | Status |
| --- | --- | --- | --- |
| 0 | Worktree, design, executable test entry point, initial compatibility inventory | Clean isolation and reproducible toolchain | Complete; detailed inventory audit remains in stage 9 |
| 1 | Bounded BSON wire codec, handshake, ping, driver connection, error replies | Malformed-frame tests and real PyMongo/Node connections | Initial driver path passes; protocol audit pending |
| 2 | Persistent collections, inserts, point reads, deletes, cursors | BSON round trips, duplicate keys, restart tests, differential CRUD | Local CRUD, count and distinct reads, collection lifecycle, database drops, default collations, grouped inserts, failed insert RecordIds and long identifier keys have differential or persistence tests. Remaining gaps include command options, namespaces, interruption and concurrency. |
| 3 | Query predicates, projection, sorting, updates, bulk writes | Operator and option cases, mixed types, arrays, null/missing, write errors | Predicates including $where, projections, sorting, pagination, updates, geographic searches and native $text queries have differential coverage. Remaining option, execution and mutation audits are pending. |
| 4 | Index catalog, unique/compound/multikey/partial/sparse/TTL/text/geo/hashed/wildcard indexes | Concurrent enforcement, query correctness, rebuild/restart, explain | Ordered, hashed, text, 2d, 2dsphere and wildcard keys share durable builds and transactional maintenance. Tests cover partial and sparse membership, TTL and uniqueness changes, hints, compound ranges, multikey history, wildcard projections and selected automatic plans. Nonbinary collation, remaining options, planner behavior, recovery and diagnostic audits are open. |
| 5 | Sessions, retryable writes, transactions, read/write concerns | Lost replies, deduplication, timeouts, isolation, commit ambiguity | One member supports sessions, retries, multi-command transactions, snapshot reads, concern defaults and local commit quorums. Distributed and prepared transactions, more conflict and timeout cases, secondary reads and multi-node acknowledgments remain open. |
| 6 | Aggregation, expressions, views, validation, collation, time series, capped collections | Per-operator and composed pipeline differential tests | Six update pipeline stages, 47 aggregate stages, 153 expressions and 23 group accumulators have partial coverage. Tests cover variables, scripting, mapReduce, validators, JSON Schema precedence, capped storage, tailable reads, view dependencies and mixed-locale joins. Standalone time-series coverage includes catalogs, compressed measurements, indexes, expiration windows, metadata writes, measurement deletion, geospatial reads, counts, bucket statistics and atomic aggregation output. Broader planning, memory limits and distributed behavior remain open. |
| 7 | Authentication, authorization, TLS, compression, connection controls | Driver auth, privilege boundaries, compressed malformed input | Snappy, zlib and Zstandard transport, SCRAM, role management, opt-in authorization, TLS and X.509. Broader operational, transport and privilege audits remain open. |
| 8 | Raft/distributed storage, change streams, resumability, operational commands | Restart/failover, durability, cross-shard transactions, topology tests | Single voters and fixed Mako Raft groups support resumable streams, retryable sessions, elections and failover. Dynamic membership, cross-host security, rollback, cross-shard decisions and operational parity remain open. |
| 9 | Remaining 8.0 commands/options and full compatibility audit | No unclassified gaps; sustained load, fuzzing and driver suites | All 124 inventory commands available on the reference standalone have partial coverage. The 38 remaining commands require additional deployment modes. Detailed command and operator audits remain open. |

Each stage can be split into independently tested commits. Stages overlap where
dependencies permit, but untested work remains pending. Update the status and
evidence after each verified increment. Continue to the next concrete gap after
a stage passes; do not stop at the first usable subset.

## Important storage constraints

The existing `mako-engine-api` facade permits 1 MiB values and a weighted
512-item transaction budget. The selected `sto-rocksdb` path permits 100,000
operations. Its encoded command allowance has increased from 16 to 32 MiB so
a 16 MiB user document fits with record and catalog framing. Codec tests check
the exact command boundary, and document tests cover exact-size persistence,
reopen, and oversized rejection. Bulk inserts use per-document transactions.

Cursor batches budget 16 MiB including projected documents, array keys and
response-builder overhead using a native STO snapshot iterator in one transaction.
A single projected result may use the reference's additional 16 KiB BSON result
allowance. A candidate fetched beyond the byte boundary is retained for the
next batch.
Dedicated cursor matrices assert plan-specific EOF timing, including empty
terminal batches where the reference discovers exhaustion on the next request.
All returned documents and byte bounds are checked.

STO retains its 1 MiB key limit. Identifiers whose canonical encoding exceeds
that bound now use digest buckets with full-value collision checks and separate
record slots. Small identifiers retain their original keys. Ordered secondary
indexes now use bounded tree entries and resolve oversized keys from durable
documents. `raft-host` admits 8 MiB commands
and the RocksDB Raft service has its own transport bound. Distributed full-size
document support remains pending; the larger local command allowance does not
change those transport contracts.

The STO worker and transaction lifetimes constrain session ownership. Use
bounded workers and keep transactions on their owning lane. Long-lived cursors
must have explicit ownership, cleanup, expiry, and bounded response sizes.
Never acknowledge durability or majority replication before the corresponding
Mako operation has actually completed.

## Test layers

1. Unit and property tests for framing, BSON values, key encodings, predicates,
   updates, projections, errors, and resource limits.
2. Storage tests against actual Mako STO/RocksDB, including rollback, concurrent
   conflicts, durable reopen, collection/index lifecycle, and exact-size limits.
3. Official-driver tests through a TCP endpoint, including both handshake
   formats, cursors, BSON types, bulk operations, and error handling.
4. Differential tests running the same cases against Mako and pinned MongoDB
   8.0. Compare results, state, and relevant error fields. Normalize only known
   nondeterministic fields and explicitly record each normalization.
5. Distributed and fault tests for replication, retry outcomes, sessions,
   transactions, change streams, process death, and network interruption.

## Development loop and storage substitution

Use `scripts/test_mongodb.sh focused FILTER` through the container wrapper for
each edit. This runs matching library tests, including saved reference fixtures,
without provisioning drivers or starting servers. For changed aggregation
cases, `capture window fill` verifies two captures per suite on a disposable
MongoDB server and replays them against the in-memory store. To run the same
traces again, use `replay /mako-target/mongodb-captures/window.hex`. The test
loads files at runtime and reports each filename and case count. Review
changes before updating checked-in fixtures. For live comparisons,
`compare union_with lookup_pipelines` runs the named suites against both
local servers using previously provisioned drivers. Run `native` and the small
driver `smoke` suite at checkpoints, and `full` at compatibility milestones.
The no-argument invocation retains the
full suite for existing callers. Reuse Cargo's target directory and captured
reference results. Recapture when the reference version or cases change.

Keep one current full-suite run rather than starting overlapping runs for every
increment. Focused tests do not establish a full-suite pass. Preserve failures
and partial results, and identify the tested revision. Production storage,
concurrency, crash/restart, and driver checks remain required at the relevant
milestones.

Prioritize missing command semantics, BSON correctness, query and mutation
results, sessions/transactions, security, and driver interoperability. Track
reference-specific planner choices, exact memory estimates, and sort ordering
among equal keys separately from functional coverage. Do not silently normalize
existing failures or report them as passing. Explain output must describe Mako's
actual execution, and any intentional difference needs an explicit disposition
in the compatibility inventory before the final audit.

The repository has `LocalEngine`, `EngineDb`, and `EngineTransaction` contracts in
`mako-engine-api`, plus an in-memory implementation in `mako-engine-sto`.
The existing facade's value and transaction bounds differ from the document
store's limits, so it is not a drop-in test backend. The
`MemBlobs` fake used by cache tests does not replace this MongoDB storage path.

The MongoDB adapter now uses handles in `storage/backend.rs` below document
execution, with real STO/RocksDB and in-memory implementations. The memory
backend is compiled for unit tests or the explicit `test-memory` feature.
`Store::in_memory()` selects it; the server continues to open durable storage.
Versioned memory rows and snapshot leases avoid copying the whole database per
transaction. Commits validate point observations and scan generations before
publishing all staged writes. Retained snapshots may outlive their workers.

Run the same storage contract tests on both implementations and replay command
fixtures through both. Parsing, BSON, queries, updates, indexes, and command
dispatch stay shared. The memory backend cannot establish durability, crash
recovery, replication, or physical storage correctness. Its disk usage is zero,
filesystem capacity is unavailable, and durable checkpoints are rejected.
The storage checkpoint passed 449 native tests, including nine shared backend
tests, strict Clippy with and without `test-memory`, two PyMongo scenarios,
two Node driver scenarios and durable reopen. One sequential run of 1,944
finds and 1,944 explains took 15.68 seconds in memory and 18.38 seconds on
STO/RocksDB after compilation. These timings apply to this fixture only.

The preceding full differential run on `2fc3b47ae` passed 2,049,281 Python
checks and 98 Node scenarios against the pinned reference. That run predates
the storage adapter.

## Aggregation checkpoint for `$unionWith`

The branch parser accepts a collection name, an object with `coll` and an
optional pipeline, or a collectionless pipeline starting with `$documents`.
It validates and optimizes before execution. The cursor opens its second
source after the upstream stages drain, including an empty first source.
Limits release active branches and can avoid opening an unused collection.
The parser counts nested lookup and union pipelines against the observed
20-level limit.

The new 134-case fixture from MongoDB 8.0.38 passes in memory and on
STO/RocksDB. It compares BSON results, batch lengths, partial results before
errors, diagnostic fields, and cursor disposal. Cases include duplicate rows,
views, nested unions, command variables, facet and lookup placement, and
replacing the foreign collection between batches. The reference fixture
SHA-256 is `ee87d8cc7b8d9f896fd122f387b26af66d080285b3998a4fc8984f08b2d652a8`.

Live PyMongo comparisons passed 134 union, 338 documents, 492 facet, 2,412
lookup envelope and 693 lookup pipeline checks on the same binary that passed
the four PyMongo and Node smoke scenarios and durable restart. Formatting,
451 native tests and strict Clippy passed. Full-suite validation of this
increment remains pending. The inventory tracks 20 partial
and 27 pending aggregation stages. View and cursor lifetime, resource limits,
validation order, nonbinary collations, distributed execution and unsupported
branch stages still need work.

## Aggregation checkpoint for `$redact`

The stage evaluates the rule at each visited document, rebinding `$$CURRENT`
while retaining `$$ROOT`. `$$KEEP` shares the original subtree, `$$PRUNE`
drops it, and `$$DESCEND` traverses objects and nested arrays with an explicit
stack. The rule variables are scoped to one stage. Dependency analysis
preserves the full input because a field reference may be evaluated at any
level. Lookup cache placement accounts for randomness in the rule.

Both backends passed 167 BSON fixture cases, and an additional unit test
traversed 2,048 computed array levels. The pinned server reproduced the
fixture with SHA-256
`ddf084c3dae08765245b85c6c87229f127c5dea4eced9796481886d2670f1e1f`.
Live comparisons passed 167 redaction, 134 union, 492 facet and 693 lookup
pipeline cases. All 454 native tests, formatting, strict Clippy, PyMongo and
Node smoke checks and durable reopen passed.
The inventory now records 21 partial and 26 pending stages. Predicate
movement, large result handling, collation and distributed behavior remain
open. Two subsequent probes found a union branch could lose its pipeline
when a preceding lookup is split into a separate cursor. They are outside
the 134 passing cases and need regression coverage.

## Aggregation checkpoint for `$sample` and lookup followed by union

When the planner separates a basic lookup from its remaining stages, a
second optimization pass now reuses the prepared union branch. Both failing
probes from the previous checkpoint pass. The expanded union fixture covers
136 cases and has SHA-256
`3d3c50987cf84138cbc833c154214cf108b16ffb6464916799d70e998fee5029`.

`$sample` assigns independent random keys to input rows and uses the existing
bounded sort and spill implementation. A zero sample skips upstream reads
and permits downstream sources to run. A sample in a lookup pipeline prevents
reuse of that sample for later input rows. The 82 deterministic cases were
captured twice from 8.0.38 with identical results and fixture SHA-256
`58f6f770a402d11fd9c006609afba2ee1af5254ed1d6fff63e1fd8306ad1b8c1`.
Thirty live randomized cases check each original BSON document, membership,
uniqueness, count and cursor boundaries. A lookup check verifies resampling.

All 385 fixture cases passed on both storage backends and a forced spill
preserved sampled values. Selected live suites passed 4,351 comparisons,
including 113 sample cases. All four driver smoke scenarios and reopen passed.
The inventory tracks 22 partial stages and 25 pending. A random storage
cursor for small first-stage samples, random metadata, optimizer behavior
and distributed sampling remain open.

## Random metadata and cross-driver GridFS checkpoint

The sample sort key now travels as document metadata. An explicit
`{ $meta: "randVal" }` expression reads it, and an ordinary BSON field of
the same name stays independent. Regression tests cover sorting by the
metadata, retaining it across shared and spilled rows, projections, root
replacement, unwind, redaction, lookup and group boundaries. The 32-case
MongoDB 8.0.38 fixture has SHA-256
`acdfa59b166d9c4f75f882a0e23f81cc66e72c60dbe044a20398f089c003bd87`.
Eight additional live cases check generated double values, order and
equality as rows move through the pipeline. Other metadata types, ranked
accumulators and full propagation and error audits remain open.

`compare gridfs_cases` exercises ten payload sizes in ordinary and strict
Stable API modes. PyMongo uploads and Node reads the original bytes, then
Node uploads reversed bytes and PyMongo verifies them. The checks include
range reads, metadata, chunk indexes, abort, rename and deletion. This uses
driver GridFS APIs. The legacy `filemd5` command remains pending.

Formatting, 460 native tests and strict Clippy passed. The final combined
run passed 6,892 live comparisons against 8.0.38, four driver smoke
scenarios and durable reopen. The live and restart runners verified the
same running executable with SHA-256
`c085dc1e04e401d41389d1b7bf07226a1c8fa4f56ef35885c67c42003a298e59`.
The live suites covered GridFS, metadata, sampling, union, redaction,
documents, facets, lookup and sorting. Full milestone validation remains
pending. The inventory has four partial projection operators and 152
partial expressions, with one expression pending.

## Collection statistics in aggregation

The first-stage `$collStats` source returns namespace, host and local time.
It reads counts and scaled storage statistics from the same snapshots as
the `collStats` command. A count-only request skips physical size and
index calculations. A zero initial batch defers the read until getMore.
Regression cases cover create and drop behavior, views, option validation,
downstream pipelines and strict Stable API requests.

Two captures against MongoDB 8.0.38 produced the same 139-case fixture
with SHA-256 `efb4c6d4359ec0ae7195c4fc7863347fa406e15bdcac48c9e48fd6f153b0f01b`.
Both the in-memory and native backends passed the replay. The live runner
compares portable fields and checks storage totals separately on each server.
It passed 1,114 comparisons across the stage, the command, `$documents`,
`$unionWith` and GridFS. Four driver smoke scenarios and durable reopen
passed with the same running executable. Formatting, 462 native tests,
strict Clippy and the server build passed. The full driver run at this
checkpoint targets 2,049,897 Python checks and 98 Node scenarios.

The inventory has 23 partial stages and 24 pending. Query execution and
latency counters, nested sources, lock contention, engine-specific fields
and distributed statistics remain open.

## Recursive foreign joins

`$graphLookup` searches one depth at a time. It keeps a set of visited
document IDs for each input so a cycle terminates and a document reached by
several paths gets the shortest distance. A positive match cache belongs
to the cursor. Its entries contain the original document, so depth fields
from one root cannot leak into another. If an array matches one requested
key, other keys in that array still require their own search.

In the first 134-case capture, only a foreign collection drop between pages
disagreed. Ten additional replacement cases showed that prior matches may
remain visible after the drop while previously unseen keys and misses see
the replacement. After adding the cache, all 144 cases passed in memory
and on Mako. Two MongoDB 8.0.38 captures produced the same fixture SHA-256
`9d6a32e4cfae446c13181ca4b26329ff2bf43b8c965ea851cddaa943ec7b19e9`.

The live run passed 4,355 comparisons across graph traversal, union, facets,
lookup, documents and collection statistics. Both drivers passed ordinary
and strict API smoke scenarios and durable reopen. Formatting, 466 native
tests, strict Clippy and the build passed. Tests sort graph results
explicitly when several orders are possible. The inventory tracks 24 partial
and 23 pending aggregation stages. Cache eviction policy, large frontiers,
fusion with unwind, collation and distributed behavior remain open.

The full integration run for `5133b2329` started on a separate copy of the
server, fixtures and driver suites. It covers the collection statistics
checkpoint. Recursive joins are scheduled for the next full run.

## GridFS checksums and connection limits

`filemd5` computes a checksum over ordered chunk payloads from one storage
snapshot. It reuses the streaming digest for persisted hashed keys. Missing
files return the empty digest. Gaps, duplicate chunk numbers and malformed
payloads return command errors. Strict Stable API v1 rejects this legacy
command. Sharded partial checksums and full option, index and resource
coverage remain open. The inventory now has 41 partial commands and 119 pending.

Both storage backends passed the 58-case fixture, captured twice from
MongoDB 8.0.38 with SHA-256
`83fb1384e5e55b5acd499db7b93c98779c511cae662ade984a2399ea71a4c48b`.
The 65,539-byte GridFS exchange initially exhausted the 32-connection
listener when Node issued concurrent chunk writes while PyMongo was
connected. With the default raised to 128, both the default driver pool
and an eight-connection pool passed. The `--maxConns` option controls the
limit. A one-slot test verified refusal of excess sockets and slot reuse.
Larger limits increase potential stack reservations and STO worker demand.

Validation passed formatting, 468 native tests, strict Clippy, the server
build, 858 live checks, four driver smoke scenarios and durable reopen.
The selected suites include exact command discovery, Node diagnostics,
cross-driver file checksums, strict API rejection and recursive joins.

## Atomic collection replacement with $out

A terminal `$out` writes an ordinary collection by name or by database and
collection. The first positive batch drains a read snapshot to an anonymous
BSON file. This lets native streaming reads finish before any writes are
staged and supports reading from the destination itself. Closing a zero-batch
cursor before getMore leaves the destination alone.

One write transaction checks that the destination catalog is unchanged,
creates a temporary collection, recreates the indexes and validation
options, inserts the rows and renames the replacement. A duplicate key or
validation failure rolls back the transaction. Large jobs need temporary
disk space and a sufficiently large write transaction. Contention, crash
boundaries, precise error precedence, time series, capped and sharded
collections need more work.

The first implementation staged a collection too early for native snapshot
reads. After separating the phases, three readbacks differed in physical
order. Tests now request an explicit readback sort and verify which rows
survive a descending sort followed by a limit. Mako's natural order still
depends on physical document keys.

Two MongoDB 8.0.38 captures produced an identical 118-case fixture with
SHA-256 `e64c77ef3baceb095a123a9b90951c24cf380f3101f875cd6879516bb34d3984`.
Both backends passed the replay. Six additional live cases checked cursor
cancellation, unique and primary key failures, validator rejection, atomic
replacement and explicit validation bypass. The selected run passed 904
comparisons. Both drivers passed ordinary and strict smoke scenarios.
Reopening Mako preserved the published documents and unique index.
All 471 native tests passed. After removing a redundant expression flagged
by Clippy, formatting, strict linting, the build, both output replays,
the 124 live output comparisons and driver smoke checks passed again.
The inventory now has 25 partial stages and 22 pending.

## Per-document aggregation writes with $merge

An ordinary target accepts the four string modes for existing documents
and an update pipeline with `$$new` and per-input `let` bindings. Missing
rows can be inserted, discarded or rejected, subject to the permitted
mode combinations. The default key uses an identifier lookup. Custom
fields must match a visible unique index and use a hinted lookup.

The first positive batch drains the same temporary file used by `$out`.
The writer checks the join keys for a batch before attempting any writes.
Each row commits separately. An immutable identifier, duplicate key,
document validation or missing-match error can leave other rows committed.
The snapshot and batch boundaries can affect partial progress, especially
for large inputs, upstream errors and writes back to the source. Hidden
indexes, nonbinary collation, concurrent catalog changes, sharding, crash
recovery and the full error and resource audit remain open.

Two MongoDB 8.0.38 runs produced 182 identical cases with fixture SHA-256
`55b405224f25249164fcb78ac3dae6d29f2bb11f1c28c690287e3cad6f249fd8`.
Both storage backends passed the replay. Extra probes caught the reserved
`new` binding, deferred validation of expressions and invalid keys late
in a batch. Seven additional live cases check a compound unique index,
missing uniqueness, invalid keys, immutable identifiers and generated
identifiers. All 1,093 selected comparisons passed, including 189 for
`$merge`. Node wrote both ordinary and strict API results. PyMongo
verified them after a durable restart. All 473 native tests, formatting,
strict Clippy checks and the server build passed. The inventory has 26
partial stages and 21 pending.

## Automatically sized aggregation buckets

`$bucketAuto` sorts evaluated keys with their original input positions.
It rounds the target count to the nearest whole row, keeps ties together
and puts any remainder in the last bucket. With `granularity`, the
boundary can expand to include more rows. The implementation supports
all thirteen named series. Selecting a boundary uses double precision.
Extreme exponents, nonfinite values and mixed numeric inputs remain
open, especially near exact Decimal128 boundaries.

The stage uses the existing group accumulators and external merge sorter.
For order-sensitive outputs, a second sort within the bucket restores the
input order. A forced spill test checks the resulting identifiers. Total
memory across sorters, accumulator limits, failure during spill, collation,
distributed execution and optimizer behavior still need auditing.

The first replay exposed a bare field path and an unknown accumulator
diagnostic. The corrected 288 cases passed on both backends and as part
of 3,902 live comparisons with MongoDB 8.0.38. Two expanded captures with
Decimal128 and 64-bit inputs produced the same 353-case fixture with
SHA-256 `36ffda45ef294e1c8d61906d98ae3fdefa876a8cbe32ba3b1d6c255fdd90c908`.
Both replays passed. The updated binary passed 994 live comparisons,
including all 353 cases, followed by ordinary and strict API tests
with PyMongo and Node and a durable restart.
All 476 native tests, formatting, strict Clippy checks and the server
build passed. The inventory has 27 partial stages and 20 pending.

## Standalone startup diagnostics

`getCmdLineOpts` returns the executable and arguments passed to the
standalone server and the explicit settings parsed from them. For
example, the adapter's `--bind 127.0.0.1:0` appears in `argv`, with
`net.bindIp` and a requested port of zero in `parsed`. The startup
parser also records the data directory, connection limit and supported
session settings. Embedded engines return empty arguments and options.
They never inspect the parent process's arguments.

The command requires the admin database and rejects strict Stable API
requests. The endpoint still lacks authorization. Every connected client
can see the startup options. Sensitive flags will require redaction before
they can be supported. Configuration files, additional server parameters
and complete validation, wire and resource audits remain open.

Two reference captures produced identical results for 537 request
envelopes after marking the server-specific success replies. Fixture
SHA-256 is `d6086f2145851b391444c1cb5e3817e49db82cd8b1ccec33739585032a7828c8`.
The in-process replay passed. The live tests validate the arguments and
parsed BSON separately on each server and compare the error replies.
All 1,326 selected checks passed, including 634 for startup options.
The two drivers also passed the ordinary and strict smoke checks with a
durable restart. A separate launch of both servers verified the explicit
connection limit and two session flags with PyMongo and Node.
All 479 native tests, formatting, strict Clippy checks and the server
build passed. There are 42 partial command entries and 118 pending.

## Parameter discovery and disk use

`getParameter` exposes the five session settings and
`allowDiskUseByDefault`. Clients can request named entries, the supported
catalog, startup or runtime settings, and mutability metadata. Help and
command discovery describe this subset. Runtime writes to startup-only
settings are rejected. The rest of MongoDB's parameter catalog, including
feature compatibility changes and replication controls, remains open.

`setParameter` checks the whole request before changing the engine's
disk-use default and returns its previous value. Queries read the default
once, and an explicit `allowDiskUse` takes precedence. A change takes
effect across connections. It does not rewrite the startup settings and
does not persist across restarts. The stateless wire test harness rejects
changes. Authorization, multi-parameter updates, duplicate diagnostics,
full wire coverage and distributed configuration remain incomplete.

Two captures of 217 request and reply pairs produced SHA-256
`0e3173d598660f6425e6dc047b97f86db2ca5ee0ba7645eb238bac02eaf5d9f6`.
The live suite also checks the five catalog selectors and uses two
clients with a 120 MiB aggregation sort. It verifies the memory-limit
error when spilling is disabled, successful execution when enabled and
both explicit overrides. A second launch with nondefault parameters
verified startup values and Node's runtime updates.

The isolation test initially put two workers on one thread. With one
worker per client thread it passed, as did all 481 native tests,
formatting, strict Clippy checks and the server build. The final live
run passed 1,497 checks including 229 for parameters. Both drivers
passed the ordinary and strict smoke tests with a durable restart.
The inventory has 44 partial command entries and 116 pending.

## Session interruption by user and pattern

`killAllSessions` and `killAllSessionsByPattern` use the same selector for running
operations and idle cursors. A UID takes precedence over an LSID in the same
pattern. Users and roles in a pattern describe the caller. An empty selector
includes every session and leaves sessionless cursors alone. A client can
reuse an interrupted session ID.

Two MongoDB 8.0.38 captures produced the same 308 command cases
(`kill_all_sessions.tsv`, SHA-256
`6cf59776c61f451c5e7db10e0808ba880bf9957c7d34611615f0107106664849`).
The 1,867 live comparisons included 444 for these commands, covering cursor
selection, reuse, and interruption during queries and getMore. The driver
tests wait for the running operation to appear in currentOp before issuing
the interrupt. The four native crates passed 482 tests.

This development server has no authorization checks. Any connected client
can interrupt other clients' sessions. Tenant IDs, authorization, distributed
interruption, raw BSON variants and exhaustive race testing remain open.

## Listing cached and stored sessions

`$listLocalSessions` captures eligible session IDs on cursor creation, including
when the first batch size is zero. Fetching a row reads its latest activity
time and skips IDs flushed from the cache. `$listSessions` uses a collection
cursor over `config.system.sessions`. The two stages share user selection with
the session interruption commands.

Two MongoDB 8.0.38 captures of 190 cases matched byte for byte
(`session_listing.hex`, SHA-256
`c526f426be0361fba5784dfc7399a6dc4517f08394c2f5007678f392084a0e7e`).
Replays passed in memory and on Mako. The 1,113 live comparisons included
session listings, interruption, discovery, literal documents and collection
statistics. An isolated test with automatic refresh disabled exercised 77
additional checks across refresh, deferred ending, removal and reuse. The
Node.js and PyMongo smoke tests passed with restart. All 484 native tests
and strict Clippy passed.

The inventory now tracks 29 partial and 18 pending aggregation stages.
Access control, distributed execution, large ID snapshots, unsorted order,
race testing, nested placement and malformed wire inputs remain open.

## Database checksum checkpoint

`dbHash` and `dbhash` stream the exact stored BSON through the existing MD5
implementation in `_id` index order. Database checksums combine collection
digests in name order. One committed snapshot supplies catalog UUIDs and
data. This permits concurrent writers while a checksum is running. The
checksums are for format compatibility only.

Two MongoDB 8.0.38 captures of 116 cases matched
(`database_hash.hex`, SHA-256
`d4772143da59cfe461d51b7487600e979e3252b315c313373d1180978df6c9cf`).
The same requests ran against both storage backends. The 1,314 live checks
covered 121 database checksums and command cases, 58 GridFS checksums, 501
dataSize checks, 633 command discovery cases and the Node.js driver. The
live tests check UUIDs against each local catalog before comparing digests.
Renaming a collection preserves both the UUID and the database checksum
in the single-collection test. Recreating it assigns a new UUID. Both
driver smoke suites passed with durable reopen. All 486 native tests passed
after updating the discovery assertions for the new command.

The inventory now tracks 47 partial commands and 113 pending commands.
Open work includes lock behavior, capped, clustered and temporary collections,
unreplicated system namespaces, cancellation races and replica sets.

## Missing values and interpolation

`$fill` supports expressions, last observation carried forward and linear
interpolation. Partitioning accepts an expression or an array of field names.
The executor reads the original numeric or date sort field for interpolation
and keeps incomplete rows across cursor batches. Value-only replacements
preserve the input order. The shared sort can spill. Rows awaiting a later
observation have a 100 MiB memory limit.

Two MongoDB 8.0.38 captures matched across 350 cases (`fill.hex`, SHA-256
`8e0402aa9452e62ec682c9f0a9d6175c9f0af3c6467f9decafcb27f986899a6a`).
Replays passed on both backends. One additional test forced sort runs to
disk and verified independently overlapping gaps in two partitions. All
489 native tests passed. The 4,014 live comparisons covered `$fill`, sorting,
automatic buckets, facets and literal sources. Both driver smoke suites
passed with restart, including Node.js strict API rejection of `$fill`.

The inventory tracks 30 partial and 17 pending stages. Extreme numeric
values, unusual paths, conflicting outputs, equal-key ordering after spills
and distributed execution need more work.

## Window functions and document frames

`$setWindowFields` supports three ranking functions, carry-forward, linear
interpolation, and ten accumulators (`$count`, `$sum`, `$avg`, `$min`, `$max`,
`$first`, `$last`, `$push` and both standard deviations). Document bounds
accept unbounded, current and integer offsets. Whole partitions and running
totals use a single accumulator per output. Moving standard deviation updates
the moments as observations enter and leave the frame. This preserves the
observed rounding differences between moving and running windows.

Two MongoDB 8.0.38 captures of 583 cases matched (`window.hex`, SHA-256
`a02e7513304e678c0445b161ad07bd4d5a8735f10c0461f2d0790bb8ebb02fca`).
In-memory and native replay passed. The 2,456 live comparisons covered
windows, fill, lookup, facets and collectionless sources. Node.js tested a
mixed window with one-row batches in ordinary and strict API modes. The
driver smoke checks passed with durable reopen. All 491 native tests
and strict Clippy passed.

The inventory tracks 31 partial and 16 pending stages. The 100 MiB window
buffer cannot spill. Some sliding frames rescan inputs for each output.
Range and time bounds, other window functions, nonfinite numeric behavior,
ordering ties, nested variable binding, cancellation and distributed execution
remain open.

## Runtime aggregation replay

`capture` starts only the pinned MongoDB reference server and checks that
two captures of each requested suite produce the same ordered BSON. It
then closes the server, runs the in-memory replay, and saves the traces in
`$CARGO_TARGET_DIR/mongodb-captures` for reuse. `replay` uses only the Rust
library tests and the requested files. It does not provision drivers, start
a server or open native storage.

All 12 checked-in aggregation fixtures at `538f10f3f` matched the new
captures byte for byte. On this host a warm replay of 2,476 cases took
4.71 seconds including Cargo. The 583 window cases took 1.62 seconds.
Recapturing and replaying the 933 window and fill cases took 6.36 seconds
with the library already built. These are measurements from one checkout.
Rust changes still require compilation. The ordinary and strict driver
smoke tests, live window and fill comparisons, formatting and Clippy passed.

## Relative offsets in sorted windows

`$shift` reads from the original documents in each sorted partition.
Negative offsets share a history bounded by the largest requested lag.
Positive offsets defer a row until its source arrives or the partition
ends. Zero uses the current row. The default applies to missing values
and offsets outside the partition. An explicit null remains null. The
100 MiB window limit includes retained history. Disk spill for these rows,
tie ordering and the remaining window functions need more work.

The first replay exposed nine requests whose generator had mutated a
nested stage after execution. The recorder now copies nested requests
before advancing the generator. Two MongoDB 8.0.38 captures of 120 cases
matched (`shift.hex`, SHA-256
`102a7e26f60189211687fd20c5b7fecf81517d88c5bf936bdcf649bed7fde70d`).
All 13 aggregation traces matched the saved fixtures byte for byte and
all 2,596 cases replayed in memory. Native storage replay, 2,576 live
comparisons, ordinary and strict Node.js and PyMongo checks, durable
reopen, 493 native tests and strict Clippy passed.

## Exponential moving averages

`$expMovingAvg` accepts a period (`N`) or a coefficient (`alpha`) and
retains one Decimal128 average per output. The result starts at the first
numeric input and skips other values. The output type changes from double
to decimal once a decimal input is observed, then resets at the next
partition. Both this function and `$shift` accept an explicitly empty
`sortBy` and reject a missing sort.

The initial 218 cases passed. Additional probes exposed seven differences
in the numeric checks and handling of an empty sort. The expanded 233 cases
matched on both backends. Two MongoDB 8.0.38 captures matched
(`moving_average.hex`, SHA-256
`05ab391c31f9297b1628774155ae93c4d22edbf9ebdacbfa93395219f48c01e4`).
All 14 captures matched the fixtures and replayed 2,829 cases in memory.
Validation passed 2,809 live comparisons, ordinary and strict driver checks,
durable reopen, 495 native tests and strict Clippy. The remaining window
gaps are tracked under `$setWindowFields` in the inventory.

## Selection in document windows

`$firstN`, `$lastN`, `$minN` and `$maxN` share the existing grouping and
array selection code. A window evaluates `n` against an empty document
when execution starts, including on empty input. With batch size zero an
invalid `n` can therefore surface on `getMore`. The first replay exposed
a difference for equal numeric values with different BSON tags. At the
cutoff a running `$maxN` retains earlier ties. A sliding `$maxN` takes the
latest tied values first. The expanded tests also cover empty sort objects
and invalid initializers.

Two MongoDB 8.0.38 captures of 406 cases matched (`window_selection.hex`,
SHA-256 `8c4ff80fe2e6d71de5a3842e2692640c6d6dcb33703ff089be6bf54613491fa0`).
The fixtures passed on both storage backends. All 15 aggregation captures
matched the checked-in traces. A warm replay of their 3,235 cases without
servers took 7.98 seconds on this host, including Cargo. Rust edits still
require a build. Live validation passed 42,647 comparisons covering the
four window operators, their group and array counterparts, and related
pipelines. Ordinary and strict driver smoke tests, durable reopen, 497
native tests and strict Clippy passed.

The window stage remains partial. The next bounds work is numeric and
time-based ranges, including sort validation, repeated keys and time units.
Probes on 8.0.38 distinguish `["current", "current"]` (one row) from
`[0, 0]` (all equal sort keys). A descending range sort returned 8947401.
Missing and nonnumeric sort values returned 5429414 even for unbounded
ranges. These observations are targets for the next differential suite.
Wide sliding frames can require quadratic work and the 100 MiB window
buffer cannot spill. The inventory also tracks the remaining operators,
raw BSON, ties, nested bindings, metadata and distributed execution.

## Numeric and UTC calendar ranges

The frame executor uses inclusive ranges on one ascending sort key. It
searches the partition's keys for each edge. A zero offset includes ties
on that side, while `"current"` identifies a row position. Date ranges use
integer offsets and the same calendar arithmetic as `$dateAdd`, from
milliseconds through years. The cases include leap days, month ends,
partitions, facets, empty frames and mixed numeric BSON tags.

Four differences remained after the first implementation. Two involved
an invalid sort key reached after valid numeric rows. The executor now
delivers completed batches before reporting the error. Two involved the
order of removable standard deviation updates. Range frames add incoming
values first. The later covariance tests also established this order for
document frames.

Two MongoDB 8.0.38 captures of 366 cases matched (`range_window.hex`,
SHA-256 `f8fdfd31770d475540a48699dead9f7d4580cdbc27942170caafc7cf2fb5c310`).
Both storage backends passed the range replay. All 16 regenerated traces
matched the saved fixtures byte for byte. A warm replay of 3,601 cases
took 7.99 seconds including Cargo and 7.29 seconds inside the Rust test.
Live comparisons passed 33,821 cases, including 30,240 date arithmetic
checks. After formatting the range error handling, the final binary
passed the 366 live range cases again. The repeated cases are excluded
from the total. Ordinary and strict Node.js and PyMongo checks, durable reopen,
499 native tests and strict Clippy passed.

Range frames currently retain a partition before returning results.
The buffer cannot spill. Error timing with mixed functions, very large
dates and offsets, nonfinite numbers, nested paths, metadata and distributed
execution require more work. The remaining functions include covariance,
derivatives, integration, set accumulation, medians, percentiles and ranked
selection. The full integration run pinned to `5133b2329` predates these
window changes.

## Set and quantile windows

Whole and cumulative `$addToSet` frames reuse group equality rules. A
sliding frame tracks all surviving values in BSON order, including
duplicates with different numeric tags. Removing the oldest representative
preserves the next one's BSON type. Tests sort sets inside the pipeline
when their output order is unspecified.

Whole and cumulative `$median` and `$percentile` frames share the group
digest. Moving frames select ranks from the sorted active values. The cases
cover partitions, ranges, empty frames, duplicate probabilities, nonfinite
numbers, expression diagnostics and digest compression at 6,100 and 12,005
samples. The common probability parser now preserves the reference's error
format for invalid numeric values.

Two MongoDB 8.0.38 captures of 270 cases matched (`window_statistics.hex`,
SHA-256 `bfd6cc9f7518df6606a5a5ae419046715615fed4d4c95b66f7d2c7c95186304d`).
Both storage backends passed the replay. All 17 regenerated traces matched
the saved files byte for byte. A warm run of 3,871 cases without servers
took 9.25 seconds including Cargo. Validation passed 8,837 live comparisons,
ordinary and strict PyMongo and Node.js checks, durable reopen, 501 native
tests and strict Clippy.

Sliding vectors can take linear work per insertion or removal. Adversarial
NaN ordering and removal, equal-value ties, larger digest inputs, resource
accounting and spill remain open. The stage still needs covariance,
integration, derivatives and ranked selection. The full run pinned to
`5133b2329` predates these changes.

## Local incremental library tests

The container wrapper accepts `MAKO_MONGODB_FAST_TARGET_DIR` for a disposable
writable local Cargo target shared by `focused`, `replay` and the replay
step of `capture`. These builds keep debug assertions and drop debug symbols.
Reference tools, saved traces and server builds keep their original paths.
The setting is optional and has no effect on native or live build profiles.

In this worktree a fresh local test target took 48.52 seconds to build
and run both window statistics replays. A warm run took 2.69 seconds.
A revision change triggered a 34.37-second rebuild and test. Two fresh
MongoDB captures plus one in-memory replay of all 270 cases took 5.06
seconds with a warm cache. Both the unmatched filter and missing fixture
checks still failed as intended. These timings depend on the filesystem,
host and build state. Allow space for incremental artifacts, which grew
to about 1.5 GiB here.

## Covariance and moving arithmetic

`$covariancePop` and `$covarianceSamp` track the two means and their
centered cross product. Only two-element numeric arrays contribute.
Nonfinite pairs affect the cross product separately. A removable total
now tracks the decimal and double counts and the signs of infinities.
`$sum` and `$avg` can narrow when a value expires and can return finite
results again after a NaN or infinity leaves the frame.

The first 419 cases exposed 338 differences, including 23 in existing
sums and averages. The initial fix left 22. The new cases showed that
incoming values are added before outgoing values are removed in both
document and range frames. A one-row sum can retain rounding history.
The corrected order passed the earlier fixtures as well. A further 28
cases combine tied keys, gaps between ranges and mixed numeric inputs.

Two captures of 447 cases on MongoDB 8.0.38 matched (`window_covariance.hex`,
SHA-256 `77e108548bb6a6051e99569de69a38f65ed45d60cc14cbf0e789fe73d4dd5a3b`).
Both storage backends passed the fixture. The 18 saved traces cover 4,318
cases and took 12.03 seconds to replay with a warm local cache. Live tests
passed 4,298 comparisons, ordinary and strict Node.js and PyMongo checks
and durable reopen. The native suite passed 503 tests and strict Clippy.

Extreme cancellation, Decimal128 exponents, noncanonical numeric encodings,
nonfinite transitions, buffer spilling and mixed-function error timing
remain open. The remaining window functions include derivatives, integrals
and ranked selection. The full run pinned to `5133b2329` predates this work.

## Derivative and integral windows

`$derivative` uses only the two endpoints of an explicit window. Repeated
endpoint keys give null. `$integral` tracks trapezoids between adjacent
measurements, subtracting expired intervals and retaining only the previous
point for growing prefixes. Both accept a single numeric or date axis.
Date results use the operator's unit, from milliseconds to weeks, independent
of the range unit.

Buffered frame errors carry the output row that failed. This allows the
driver to consume earlier batches before the first affected getMore.
The first 604 cases matched. Of 137 additional cases, 12 exposed parser
precedence. Validation now checks the sort pattern before the bounds, the
bounds before the operand, and the derivative's explicit-window requirement
after the operand.

Two captures of 741 cases on MongoDB 8.0.38 matched (`window_calculus.hex`,
SHA-256 `eda1b4152ee9b59816268529a4dec8ace9bafaf481f93e8df7dc99a99046ea6a`).
Both storage backends matched. All 5,059 saved aggregation cases replayed in
10.98 seconds with a warm cache. Live comparisons passed 5,039 cases.
The first Node.js test used a 32-bit integer with `$toDate`, which MongoDB
also rejects with code 241. With a BSON long, ordinary and strict Node.js
and PyMongo checks and durable reopen passed on the same binary. The native
suite passed 505 tests and strict Clippy.

The conversion error text for unsupported integer-to-date casts differs.
Further work includes ranked windows, exceptional arithmetic, extreme
dates, error ordering at partition changes, dependent metadata and
the window buffer's memory limit and lack of spill. The running full suite
is pinned to `5133b2329` and does not cover these changes.

## Ranked windows and bounded aggregation sorts

`$top`, `$bottom`, `$topN` and `$bottomN` have an inner sort pattern
independent of the stage order. Whole and growing frames use the group
heap. Moving frames retain candidates in key order. With tied keys a
growing `$bottom` retains the first winner, while a moving `$bottom` takes
the last surviving equal value. Applications can add a unique key to
both sorts to specify a deterministic order.

The first 585 ranked-window cases passed. Extending that set to 683
exposed 32 differences in the outer sort's permutations on 20 rows.
Using the existing fallible compatibility sort resolved them. A separate
216-case sort matrix exposed 124 differences with limits. The bounded
sort now builds a heap after K entries, discards noncompetitive entries
and replaces the worst retained entry for a better key. It orders a
full heap with heap sort and shorter runs with the general comparison
sort. Retention is bounded before the spill threshold.

MongoDB 8.0.38 repeat captures matched for `window_ranked.hex` (SHA-256
`5492655d4d68d1369abbe3a393f37b93178e05a79bef3be96040b404a3fcbd45`)
and `sort_ties.hex` (SHA-256
`20de2313388f569c45746ced832034fc3c4661ff69d46c456c9b7981c1663e8e`).
Both storage backends passed. All 21 regenerated aggregation traces matched
their saved files byte for byte. The 5,958 cases replayed in 14.42 seconds
inside the Rust test. Validation passed 19,020 live comparisons across
21 suites, ordinary and strict PyMongo and Node.js checks, durable reopen,
509 native tests and strict Clippy.

The [8.0 window catalog](https://www.mongodb.com/docs/v8.0/reference/mql/window-functions/)
also links to `$minMaxScaler`. The pinned server rejects that name with
code 9, as it does for `$concatArrays`, `$setUnion` and `$mergeObjects` in
window output. Mako keeps that behavior. The window stage remains partial.
Outstanding work includes spill and tie behavior across runs, nested paths,
metadata, collation, initializer and mixed-function error order, resource
limits, cancellation and distributed execution. Wide moving rankings can
still take linear work per output. The full suite on `5133b2329` predates
this change.

## Conversion targets and diagnostics

The matrix covers 18 source types, 21 named targets, numeric type codes,
conversion aliases, constant folding, lazy fallbacks and errors after
cursor continuation. MongoDB 8.0.38 accepts Int64 milliseconds as a date
and reports a conversion failure for Int32. The initial matrix exposed
494 differences in unsupported conversion diagnostics. The second suite
found 379 differences in argument validation, number parsing, overflow,
ObjectId, UUID and binary format diagnostics. Mako now reports both type
names for unsupported pairs and preserves argument-specific reasons.

Repeated reference captures matched for the 1,036 cases in
`conversion_types.hex` (SHA-256
`c3cab741a1b71b15c0cdb69644196dcf3a812fc0e39e2c8733f82f50fa62a7bf`)
and the 448 cases in `conversion_errors.hex` (SHA-256
`3a08b8b274910f3fddf20a00c76dbfdaa6d450dd4f514739105aa26a10dadcfa`).
Together they replayed in 0.73 seconds in memory. Both storage backends,
53,767 live comparisons across 11 suites, ordinary and strict PyMongo and
Node.js checks, durable restart, 513 native tests and strict Clippy passed.
PyMongo could not re-encode subtype 255 in the fixture recorder, so those
cases return hex and Node.js checks the binary subtype and bytes directly.

All ten conversion operators remain partial. Remaining work includes
malformed and relative dates, unusual numeric input, raw BSON diagnostics,
allocation and cancellation boundaries and error context across commands.
The long-running full suite on `5133b2329` predates this change.

## Gap generation with $densify

The [8.0 range specification](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/densify/)
accepts explicit half-open bounds, the full input range and per-partition
bounds. The parser uses the existing spillable sort. The new stage keeps a
point per partition and one pending input row while it generates missing
rows across batches. A final sort is needed for deterministic ordering of
the remaining partitions. An explicit range with no partitions can produce
rows over an empty source.

The first 902 captures matched after the stage was connected. The next
222 cases found 86 differences. MongoDB uses a predecessor for some
explicit ranges. Subtracting and then adding a step can change a calendar
date near the end of a month, a decimal exponent, a floating-point value
or an integer width. Advancing only when another row is requested also
preserves errors at cursor continuation and avoids advancing past the end
of a partition.

Both storage backends passed all 1,124 cases in `densify.hex` (SHA-256
`8386b7fc5225d5b857a553c6d96b8696e26ba7ce2017881368b0c2fac0538b75`).
Regenerating all 24 traces on MongoDB 8.0.38 produced identical files.
Their 8,566 cases replayed in 16.53 seconds in memory. Validation passed
9,548 live comparisons in 17 suites, including five generation limit cases,
ordinary and strict PyMongo and Node.js tests, durable restart, 515 native
tests and strict Clippy.

The reference counts generated documents and checks the 500,000 limit on
the next request. Partition memory accounting is approximate. Limit changes
at runtime, cancellation under load, sort spills, complex multikey paths,
collation, nested plan rewrites, time series and distributed execution
remain open. The full regression run on `5133b2329` predates this change.

## Stable API catalog validation and command replay

`validateDBMetadata` accepts an optional database and collection scope.
Its [API parameters](https://www.mongodb.com/docs/v8.0/reference/command/validateDBMetadata/)
describe the metadata being checked. The command itself is unavailable
under strict Stable API v1. Strict checks of stored sparse indexes report
code 323 in `apiVersionErrors`. A view containing `$fill` can instead fail
the whole command. Scoped validation uses the stored definition directly.
An unscoped scan shares catalog enumeration with `listDatabases` and
ignores dropped database generations.

The capture tool now accepts complete single-command replies alongside
cursor traces. It runs each sequence twice against the pinned server and
compares ordered BSON before replay. The 171 cases in
`validate_metadata.hex` (SHA-256
`1213f31b579710f1d9a457b9a1bf7b642213f638c8e6152869c17bc912efd5f7`)
cover command options, sparse and ordinary indexes, views and catalog
changes. They passed both in memory and on durable Mako. The live run
passed 1,979 comparisons in eight suites including Node.js discovery and
index changes. Ordinary and strict driver smoke tests, durable restart,
517 native tests and strict Clippy also passed.

Remaining work includes catalog types outside the current implementation,
deprecation checks, ordering across namespaces, truncation at the BSON
boundary, concurrent changes and authorization. The earlier full run on
`5133b2329` does not exercise this command.

## Standalone collection and index validation

`validate` examines a committed snapshot. The record scan checks decodability,
identifier placement, schema compliance and the expected secondary keys.
A separate ordered traversal checks tree balance, key order and uniqueness,
entry prefixes, record ownership, secondary locator mappings and array path
history. Full validation also checks physical index cardinalities for
unreachable nodes or entries. Metadata mode reads the catalog and index
headers without scanning collection records. The standalone command rejects
background validation and conflicting options.

The 254-case MongoDB 8.0.38 trace checks command envelopes, flag combinations,
UUIDs against listCollections, long identifiers and keys, sparse, hashed,
compound, multikey, partial, unique and hidden indexes, DDL and writes, views
and validator warnings. The capture verifies per-run UUIDs and filters only
recognized transient WiredTiger table verification warnings. The checked-in
trace has SHA-256 `2cac0d5ce49239c046d5fdda7d11eb5a792f6a82b83e9634584c22f02be25f5d`.
Tests deliberately damage disposable in-memory records, locators, index
headers and tree entries. Repair on damaged data fails without making changes.

All 26 command and aggregation traces regenerated byte-for-byte and passed
8,991 in-memory cases. The native gate passed 524 tests and strict Clippy.
Binary `912f000627a855da5c8aeadfa37427e3aa5bce2d7ada1a514c428c3bae0ca387`
passed 3,214 comparisons across 11 live suites and ordinary and strict PyMongo
and Node smoke scenarios with durable restart. The long regression run on
`5133b2329` predates this command.

Further work includes safe repair, exact record-level diagnostics and BSON
conformance checks, remaining metadata and concurrency cases, replica sets and
authorization. Mako has no independent cached count or WiredTiger tables.
The inventory now has 49 partial and 111 pending commands.

## Cluster catalog aggregation on a standalone store

The `$listClusterCatalog` source reads the active collection and view metadata
for a database, or all active databases when called on `admin`. It opens an
immutable file-backed snapshot at the first nonzero batch. The pipeline can
then sort or filter the results and a later getMore retains the original
metadata. The standalone output supports `tracked`, `shards` and
`balancingConfiguration`. Sharded routing and balancing, unsupported namespace
types, internal system databases, detailed explain and authorization remain open.

The replay harness now carries apiDeprecationErrors across getMore. Aggregation
also checks writeConcern on read pipelines and matches the collectionless
lookup error for a missing source. The MongoDB 8.0.38 catalog trace covers 384
cases including 80 read pipeline write-concern checks. Its SHA-256 is
`546bd13c44ad4b96d468c40b731dff068173bfc64d1037bc8739edcc9100b97f`.
All 27 captures regenerated identically and passed 9,375 in-memory cases.
The native gate passed 526 tests and strict Clippy. Binary
`4a7d5f1d270602eafb452ec79f11bf3f2b58df94e43b2dd172cad5082f578c3c`
passed 5,355 checks across 12 live suites including PyMongo and Node comparisons
against listCollections. Both drivers also passed ordinary and strict smoke
tests including durable restart. The earlier full run on `5133b2329` excludes
this change. The inventory has 33 partial and 14 pending stages.

## Per-index operation counters

`$indexStats` opens its snapshot on demand. It reports the host, key pattern,
index specification, 64-bit number of user operations and time of registration.
Counts follow selected plans for find, aggregate, count, distinct, update,
delete and findAndModify. Count can now select the same eligible single
secondary index used by find. Each cursor counts once when opened. Maintenance
operations, explain and subsequent batches leave the counters unchanged.

Mako publishes index registrations and retirements after catalog commit.
Same-database rename preserves existing counters. A replacement index has a
new identity, so readers of earlier snapshots cannot increment its count.
In-memory and durable concurrency tests cover stale readers, with additional
tests for rollback and restarting. Planner divergence, nested access paths,
in-progress builds, DDL races and distributed statistics remain open.

The 265-case MongoDB 8.0.38 trace has SHA-256
`cc54c39d840e2459011329f7ef17cacd032c1018c1ab6acdb81437fcd2482dd1`.
All 28 traces regenerated byte-for-byte and passed 9,640 in-memory cases.
The native gate passed 531 tests and strict Clippy. Binary
`235543472640e6dcd954e8eaaa438a349eecb8e7a022b52f43d0bef2ced209e4`
passed 32,258 live checks in 19 suites, including direct Python and Node
checks for stable timestamps and increasing counts. Both drivers passed
ordinary and strict smoke checks across restart. The long run on `5133b2329`
predates these changes. The inventory has 34 partial and 13 pending stages.

## Classic plan cache diagnostics

`$planCacheStats` shares the collection source and deferred cursor behavior
of `$indexStats`. It exposes active and inactive plans. Classic identifier
and secondary trials record keys examined, documents fetched, rows returned,
work and scores. The snapshot uses shared immutable details and releases the
cache lock before encoding or writing rows. Optional query details, which
can include literals, are capped at 64 KiB per entry and 64 MiB per process.
Plans remain available if those limits prevent saving details.

Mako computes its own opaque identifiers and size estimates. Candidate sets,
plan descriptions, expression and projection canonicalization, distributed
output, concurrency and slot-based execution still require work.

The 334-case MongoDB 8.0.38 trace has SHA-256
`a07bb06baf85864b51f6327da5d96e546f593dcb07a022095eb62f9eac08f5a4`.
All 29 traces regenerated byte-for-byte and passed 9,974 in-memory cases.
The native gate passed 534 tests and strict Clippy. Binary
`876b5a9e147088369c73d04fa4a397c11649b1dbcf800621d598577597e3e4d2`
passed 4,550 live checks in 11 suites, including cursor lifetime tests
across plan invalidation. PyMongo and Node passed ordinary and strict
smoke tests across restart. The long run on `5133b2329` predates these
changes. The inventory has 35 partial and 12 pending stages.

## Collection index filters

`planCacheSetFilter`, `planCacheListFilters` and `planCacheClearFilters`
share the query shape parser with `planCacheClear`. Filters take precedence
over hints during find, aggregate, count, distinct and write planning.
Explain and plan cache diagnostics expose filter use. A filter change
evicts affected active and inactive choices. Clearing all filters retains
plans for shapes that had no filter.

A read transaction takes a shared snapshot of the filters when it opens
the catalog. A writer publishes changes at commit. Tests cover rollback,
concurrent replacement, stale readers, dropped collections, index changes,
renames and fresh state on reopen. A collection's filters must fit one BSON
reply. Remaining gaps include nonbinary collation, canonical rewrites,
multiple eligible indexes, partial-index planning, nested sources,
resource limits, authorization and distributed operation.

The 865-case MongoDB 8.0.38 trace has SHA-256
`5b1f757ccbe26bb45d2b71a9e151afe41624ce724a2793fdc6f490172523f182`.
All 30 traces regenerated byte-for-byte and passed 10,839 in-memory cases.
The native gate passed 538 tests and strict Clippy. Binary
`e3fd77880d7c02f63a0cd6a80434ea02c2e5b568a32f8523d729f2804136dee1`
passed 36,473 live comparisons in 22 suites. PyMongo and Node passed
ordinary and strict smoke tests across restart. The long run on
`5133b2329` predates the filter commands. The command inventory now
contains 52 partial and 108 pending entries.

## Standalone query settings and sampling

`$querySettings` and `$queryStats` process their options and open database
pipelines. These sources are empty under the current standalone defaults.
The reference ran with `internalQueryStatsRateLimit` set to zero. The
following pipeline can still generate rows, including through a facet or
a union. The server checks the aggregate namespace before parsing stages.

`setQuerySettings`, `removeQuerySettings`, `configureQueryAnalyzer` and
`$listSampledQueries` report the standalone restrictions. The commands
share validation for session attachment, API rules, read preference, help
and admin database scope with connection and operation diagnostics. The
positive replicated paths remain open. So do statistics collection,
identifier transformation, nonzero sampling rates and resource controls.

The 1,349-case stage trace from MongoDB 8.0.38 has SHA-256
`f16ce2f4675f02b9061f0c15351ac67820f0ee429de3d81c5856cbb83fec29cb`.
The 901-case command trace has SHA-256
`743152de7827bfa0bd4a47a85ac78a37f93133a67035a6069b0f2e0324c30110`.
All 32 traces regenerated identically and passed 13,089 in-memory cases.
The native gate passed 542 tests and strict Clippy. Binary
`00011d0604395a2b52b26c8ec4685f2173306ceee3c2ee66c7eb51713c318a2d`
passed 6,854 live comparisons in 17 suites and ordinary and strict PyMongo
and Node smoke checks across restart. The run on `5133b2329` predates these
changes. The inventory has 55 partial and 105 pending commands, plus 38
partial and nine pending stages.

## Standalone change streams and search

`$changeStream` checks stream options, token field types, read concern and
the target namespace, including whether the collection is a view. PyMongo
and Node receive the standalone error from client, database and collection
`watch()`. Stream execution, token resumption, pre-images, post-images and
large event splitting need replication support. The pipeline parser checks
the placement of `$changeStreamSplitLargeEvent`. The standalone also
reports the router restriction for `$shardedDataDistribution` and the
default feature restriction for `$rankFusion`.

The search and vector search stages and search index commands address
a deployment without a search service. The tests use the real driver
helpers and check that failed search index operations leave documents
and regular indexes intact. Search execution remains open.

The 1,441-case stage trace from MongoDB 8.0.38 has SHA-256
`8dfb43ea0b17a3b66c0a107d0d48972595cb14f1fa212c7bab90e8c0348cc940`.
The 670-case command trace has SHA-256
`f6ba9959650d3c1d52e621baf4e41702ac305b7032a387b8381416f0bdbc27cb`.
All 34 traces regenerated identically and passed 15,200 in-memory cases.
The native gate passed 546 tests and strict Clippy. Binary
`0a9951db00d3053de3cd5494f4e4f886820a99490aeca7abbc1f5fc6e7087455`
passed 10,666 live comparisons in 19 suites and ordinary and strict PyMongo
and Node smoke checks across restart. The inventory has 58 partial and 102
pending commands, plus 46 partial stages and one pending stage, `$geoNear`.
The separate run on `5133b2329` predates these changes.

## Geospatial predicates across reads and writes

`$geoWithin`, `$within` and `$geoIntersects` use the same predicate in
`find`, aggregation, views, validation, count, distinct and write filters.
The matcher distinguishes a single coordinate pair, an array of locations
and a GeoJSON multi-geometry. Flat boxes, circles and polygons use Cartesian
coordinates. Spherical caps take radians. GeoJSON uses `s2rst` 0.5.2 to
handle spherical edges, holes, strict winding order and the antimeridian.
The parser checks rings, CRS declarations, finite coordinates and bounds.
A malformed stored geometry fails the predicate. A malformed query fails
during parsing. An ordinary partial index can use a geographic filter and
updates change its membership when a point crosses the boundary.

Comparing complete write replies exposed a field ordering difference.
Insert, update and delete now put the count first, optional write errors
and upsert details next, then the modified count for updates, and `ok`
last. This also applies to replies with unacknowledged write concern.

The 1,959-case trace from MongoDB 8.0.38 has SHA-256
`92e07e6f19c98f495420e3a3a1e280b8147c94118edd2c59decf6f807f325c46`.
All 35 traces regenerated identically and passed 17,159 in-memory cases.
The native gate passed 549 tests and strict Clippy. Binary
`73409099bdb6576d929ab786196d0e4fef3c2e4a5c6e290f7e766a864937ba5f`
passed 29,748 live comparisons in 15 suites. Ordinary and strict PyMongo
and Node cases included geospatial reads and writes. The smoke suite also
verified durable restart. The inventory has 28 partial and three pending
query operators. Distance queries, spatial indexes, numerical edge cases,
degenerate topology and resource limits remain open at this checkpoint.

## Geographic secondary indexes

The ordinary durable secondary tree now builds, maintains and validates
`2d` and `2dsphere` entries. Grid keys interleave scaled coordinates and
preserve binary subtype 128. Spherical index versions 1 and 2 store cell
strings. Version 3 uses signed 64-bit S2 cell IDs. Geographic components
drive sparse membership, except for version 1. Compound trailing columns,
partial filters, unique keys and dotted arrays are covered by the write
and validation cases. The catalog preserves raw numeric options across
restart and distinguishes the typed first batch from later cursor pages.

Positive conjunctions in `find` can select a geographic index. The planner
narrows planar scans with a 16-cell grid and version 3 spherical scans
with descendant intervals and ancestor keys. Every candidate is fetched
and checked against the original geometry. Disjunction and negation alone
cannot justify a sparse scan. Old spherical versions use the full index.
A durable regression checks that a uniqueness error and a coordinate
error preserve both indexes, and that a subsequent move survives reopen.

The 1,499-case MongoDB 8.0.38 trace has SHA-256
`a59351c0fffa967a20083dce03c239494576677c4055946957933ca6ae148800`.
All 36 traces regenerated identically and replayed 18,658 cases in memory.
The native suite passed 552 tests and strict Clippy. Binary
`69f6eb871d22b9502a59b5e12a39cd9afd2cd5e169edd246fc491a78cbc338e4`
passed 31,263 comparisons in 16 suites, including 1,515 geographic index
checks and Node.js tests with and without strict API mode. Both drivers
also passed the restart smoke suite. The longer run on `5133b2329`
predates these changes. Remaining work includes proximity queries,
covering edge cases, automatic selection across commands, plan competition,
diagnostics and resource limits on large or complex keys.

## Distance queries and the $geoNear source

`$near`, `$nearSphere` and `$geoNear` share index selection, cell traversal
and distance measurement. Version 3 spherical scans subtract previously
visited cells from each S2 ring and check split cells against the ring.
Planar scans use the index grid. A multikey row contributes its closest
location. The distance queue handles ties and skips a repeated key from a
row that was already returned. An explicit sort can reorder the results.
A leading limit can end the search after the nearest rows are known.

The pipeline source supports command and lookup variables, a query,
distance bounds, scaling, nested distance and location fields, hints,
views and selected nested pipelines. Location and unscaled distance
metadata survive projection and sort spills. Count and distinct stream
matches. Write cursors retain record incarnations and recheck documents
after transaction boundaries. The reopen test exercises nearest-neighbor
reads before and after moving a point and verifies failed writes leave
both index families unchanged.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| `near_find` | 607 | `11a15c606b73795f5f98f896a7c73d6461c4f3604faf5e8ddece0009d754f1c8` |
| `geo_near` | 719 | `f7e3f0b1efd18219d2bb4e22513309917059241efcf21c8bcde48238bce31df8` |
| `near_commands` | 725 | `8aae7862fe1c92056c59edc27c71d5a0fe3339b0ce2a2852ca54ce0c3bd3d565` |
| `near_options` | 718 | `d9f1bac34b1c3cb09a5b22a23ad7e5b730e9374c86612960805f45913221f303` |

The 40 captured suites regenerated identically and replayed 21,427 cases
in memory. Native validation passed 562 tests and strict Clippy, including
durable replay, small-memory spills, and restart. The pinned executable
`63c8a400ccd6ed8c6591f1a1e9900be33a6df4186c405fb698bccb1f5975c89a`
passed 34,094 live comparisons in 21 suites and the PyMongo and Node.js
restart checks in ordinary and strict API modes.

Each of the 47 inventoried stages now has some coverage. This includes
standalone errors for deployment-dependent features. The inventory audit
found and added the missing `$text` query entry. Remaining proximity work
includes exact planner and explain output, concurrent cursor changes,
distance ties across spills, numerical edges, huge geometries, time series,
nonbinary collation and distributed execution. The longer aggregation run
on `5133b2329` predates this change.

## Native text index storage and catalog

A native [text index](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-text/)
uses the existing secondary tree. Each document contributes one key for
each distinct non-stop word. The stored tuple contains the scalar prefix,
the term, the weighted score and any scalar suffix. Catalog reads preserve
the normalized `_fts` and `_ftsx` columns and the field weights. A hint
on that index enumerates its members. Ordinary filters on fields named
`_fts` or `_ftsx` must still inspect the original document.

The tokenizer uses Unicode 8 simple case folding, language-specific
Snowball stemming and stop words identified through reference queries.
See the [language data notes](../../crates/mako-mongodb/src/text_search/NOTICE.md)
for sources, licensing and regeneration. Long terms use the version 2 or
version 3 prefix and digest. Tests compare duplicate-key reports down to
the bytes of those values. Text wildcard paths are distinct from ordinary
wildcard indexes, which remain open.

When `validate` finds no remaining multikey entries in a healthy index,
it rechecks the complete collection under the write gate before clearing
stale multikey history and invalidating cached plans. Metadata-only checks
leave the flags intact. Damaged collections still require separate repair
work. Strict API catalog checks now include text indexes.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| `text_indexes` | 912 | `6392bbe7c80a4aba5b32bc0b16f28f59fa724a52eba87a0c8f07236c65d63168` |
| `text_catalog` | 360 | `9f7788b5ed2c3aba64df7c02928cbca246c9048680c39b1254e726f81f79711a` |

Both traces replayed on the in-memory store and Mako. The 42 registered
suites regenerated byte-for-byte and replayed 22,699 cases in memory.
The native run passed 565 tests including text-index rollback and reopen.
The subsequent catalog corrections passed both additional replay tests
and strict Clippy. The pinned executable
`2f2bfc8efea035194b39631bc3c305827bf8544d5d7f98f4d274065a9de6b37d`
passed 39,065 live comparisons in 26 suites and both PyMongo and Node.js
restart checks in ordinary and strict API modes.

The live metadata run found that MongoDB returned violations across
collections in a different order. The same 161 namespace and index pairs
appeared on both servers. The text suites now remove their private test
databases after collecting their replies. Cross-collection ordering,
legacy language processing, unusual encodings, large keys, build failures,
recovery under concurrent writes, remaining command options and detailed
query plans require more coverage.

## Native text queries and scores

The query planner binds [`$text`](https://www.mongodb.com/docs/v8.0/reference/operator/query/text/)
to the collection's text index. It applies the index language and version,
checks compound prefix equalities, and seeks each positive term by score.
The cursor keeps a set of record identities across terms and indexed
`$or` branches. Phrase tests, exclusions and sensitivity checks run against
the original indexed fields. The [text score](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/)
travels separately from user fields, including across aggregation sort
spills. A projected `findAndModify` post-image retains the original match
score. An upsert has no original score.

The command tests cover missing collections, views, hidden and partial
indexes, update and deletion scans, changes to the indexed text or scalar
prefix, and Stable API errors. Pipeline tests include views, paginated reads,
`$lookup`, `$unionWith`, metadata expressions and stage placement. The
driver smoke test reopens a compound text index after updates, verifies
the replacement keys and checks the scores and prefix isolation.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| `text_query` | 760 | `8c9feb32145f9f5c810f50fc7e62a4b677335d08bf432d5f7828b2e4f6e74516` |
| `text_languages` | 1,989 | `90d85c3548a1b1d74b7325256818ad9137a4342bba4c99238c8718c8df7b100b` |
| `text_options` | 1,003 | `6f75ef8f19dc4d03fe9396bda156e8be252e77787c3467874a1a49b52d8b4726` |
| `text_aggregate` | 876 | `41c73a8a045918e408da2cab137ab8199981ca6601a8e552e4dd7d6e1c2ee3f6` |
| `text_commands` | 1,416 | `e37a462bff09018430ac0a728c823e5149528a54e1711e6178faf17fc8669b2d` |

The 47 captured suites regenerated byte-for-byte and replayed 28,743
cases in memory. The native build passed 578 tests and strict Clippy.
Executable `21e0dabb18b14e49b5c796e146a2f065cd0f4219aab8d67835081d649c67576b`
passed 45,121 live checks in 32 suites. The smoke test passed in ordinary
and strict API modes with PyMongo and Node.js, including a durable reopen.

The next audits include text explain plans, ordering and score availability
across competing or disjunctive plans, deep paths, extreme query and key
sizes, language edge cases, legacy versions, write conflicts and metadata
propagation through additional pipeline optimizations. See the
[operator inventory](../../tests/mongodb/compatibility.json) for open gaps.

## Text query plans and suffix filters

A [find explain](https://www.mongodb.com/docs/v8.0/reference/explain-results/)
reports the text index, prefix equalities, search terms and original quoted
phrases. A reverse seek scans each positive term. Without a score request,
multiple seeks use `OR` to deduplicate record identities. `TEXT_OR` accounts
for every posting when the plan requires scores. `TEXT_MATCH` records
rejected documents before the residual filter. When an outer `FETCH`
examines the same document again, MongoDB counts that examination too.

For a compound text index, an exact comparison on a scalar suffix can
reject a key before fetching its document. Missing fields use the null key,
so a null comparison remains a document filter. The tests compare
execution counts, plan trees, all three verbosity options, `returnKey`,
early limits, projection and sort placement, and updates to the suffix.
They omit timing, engine identifiers, plan hashes, scheduler counters and
allocation sizes from the portable comparison.

The `text_explain` trace has 1,703 cases and SHA-256
`7ca2c3f39ee06c07514516603be1f74e059262a35e22a6ada3b730ee82428f64`.
All 48 suites regenerated identically against MongoDB 8.0.38 and replayed
30,446 cases in memory. The native build passed 580 tests and strict Clippy.
Executable `498e9f19ef7ff6621a8e4c36e421e7bae8199df978988086df3fc4c570401376`
passed 46,829 live checks across 33 suites, including PyMongo and Node.js
text plans, and the separate driver smoke and durable restart checks.

Remaining cases include an indexed disjunction with non-text branches,
alternate plans, failed execution, server-specific scheduling counters,
oversized output, and index invalidation under concurrent writes. Other
commands still need their own explain implementations.

## Standalone replication and sharding commands

MongoDB 8.0.38 Community Server advertises 25 additional commands in this
group. The local catalog now lists 83 commands and one optional test command.
Twenty of the additions occur in the 160-command inventory. The other five
are internal replica commands for RBID, heartbeats, votes, step-up and
position updates. Their presence in command discovery is independent of
whether a server has a replica-set configuration.

The endpoint checks namespaces, ordered command and generic fields, Stable
API restrictions, help, database scope, concern values and deadlines before
returning the standalone outcome. The default concern parser checks proposed
settings separately from the concern on the operation itself. Sharding state
reports disabled. Replica requests do not elect a primary or write an oplog.
The shard-key analyzer checks the proposed key and sampling options before
rejecting a standalone deployment. The `cleanupOrphaned` legacy error can
omit both numeric code and code name.

The four fixtures contain 1,598 replica requests, 920 shard requests, 1,029
raw OP_MSG exchanges and 2,280 requests for 38 commands absent on this
reference deployment. Wire replay preserves duplicate keys, checksums,
document sequences, reply flags and response correlation. Live checks also
send a ping after each request. The 38 commands remain pending. The coverage
report counts their standalone evidence separately. Its inventory has 78
partial and 82 pending commands at this checkpoint.

All 52 fixtures regenerated byte-for-byte and replayed 36,273 cases on the
in-memory backend. The normal build passed 588 tests and strict Clippy.
Executable `e83fbd8020805f2863a1a1e7c851d6ad8ecef5889f76d3f45ba13d1cc991333d`
passed 19,614 live comparisons in 28 suites including command discovery,
session management and read and write concern regression tests. Ordinary
and Stable API PyMongo and Node.js smoke tests passed with a durable restart.

Remaining work includes authentication, authorization, multi-node lifecycle,
replica-set configuration, elections, cluster defaults, shard and config
metadata, router dispatch and failover. These tests use standalone instances.
See [replica status](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetStatus/),
[cluster defaults](https://www.mongodb.com/docs/v8.0/reference/command/setDefaultRWConcern/),
[sharding status](https://www.mongodb.com/docs/v8.0/reference/command/shardingState/) and
[oplog notes](https://www.mongodb.com/docs/v8.0/reference/command/appendOplogNote/).

## Standalone index commit quorum

The [setIndexCommitQuorum](https://www.mongodb.com/docs/v8.0/reference/command/setIndexCommitQuorum/) command now parses the
namespace, quorum and ordered index names before checking command options.
A catalog snapshot distinguishes missing collections, views and collections
without a quorum-controlled build. The parser shares quorum validation with
[createIndexes](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/). Doubles truncate and Decimal128
ties round to even before checking the allowed range. For repeated options,
type errors precede duplicate detection, which precedes range and array
element checks. The typed command reads the OP_MSG body independently of
additional document sequences.

The 726 checks include 54 raw wire requests. They passed on both the memory
and durable test backends and strict Clippy passed. Executable
`9d72fb095d7306ec7dee7c83caf80fd1904e32ba73cd8acd5d960311895579d7`
passed 9,403 comparisons across 14 live suites plus ordinary and Stable API
PyMongo and Node.js smoke tests and a restart. The inventory tracks 79
partial and 81 pending commands. Changes to active replicated builds,
elections, authorization, deadline and malformed BSON audits remain open.

## Standalone index rebuilds

[reIndex](https://www.mongodb.com/docs/v8.0/reference/command/reIndex/) scans source records into a replacement
identifier tree and a replacement for each ready secondary tree. A single
catalog transaction publishes the group. The original record keys, locators,
UUID, collection generation, validation options and index specifications stay
in place. Partial, sparse, hashed, text, multikey, geographic and unique keys
use the same insertion logic as ordinary index maintenance. A cursor still
using a retired index fails with code 175 and the index name. Natural scans
can continue across the switch. Physical index identities also distinguish
the usage counters of retired trees and replacements.

The local store holds its write gate through multiple bounded transactions.
Durable cleanup markers cover unpublished trees during construction. The
publication transaction transfers cleanup to retired namespaces. Initial
catalog versions share an identifier tree namespace with data records.
Cleanup can restrict itself to tree nodes, entries and multikey metadata
under such a namespace. A later collection drop supersedes that work with
full namespace cleanup. Catalog version 4 adds a separate identifier tree.
The reader accepts legacy records and versions 1 through 3. Older binaries
that require one of those formats cannot open a rebuilt collection.

Recovery tests interrupt a rebuild partway through the scan, roll back a
publication, replace damaged trees and reopen during cleanup. A reader keeps
the old snapshot through a concurrent rebuild and reclamation. The initial
regression run found that write operations still counted access against the
collection generation. Updates, deletes and findAndModify now use the new
identifier tree for accounting. Index statistics and plan-cache filter
replays then passed on both storage backends.

All 54 fixtures regenerated byte-for-byte, including 305 reIndex records.
The 37,304-case memory replay and 595 native tests passed with strict Clippy.
The pinned binary `50f152d42f8a3b6b458d32ff593ab60df4ab049edf378e9086310bceabb5f05f`
passed 40,817 live comparisons across 29 suites against 8.0.38, then the
ordinary and Stable API PyMongo and Node restart checks.

The gate is global to the store. A rebuild delays writes and new snapshot
acquisition on unrelated collections. Limits on a single record's expanded
keys still apply. Special collections, races with active builds, authorization
and replica-set execution need separate coverage.

## Local storage maintenance and backup locks

[compact](https://www.mongodb.com/docs/v8.0/reference/command/compact/) visits
the ranges for documents, generation and locator metadata, the identifier
index and each ready secondary tree. RocksDB estimates the physical bytes of
the ranges. A native snapshot supplies the live data and versions. The
estimate uses their difference with saturating arithmetic and checks the
free-space threshold before compacting. Tests with repeated flushed
overwrites check actual space reduction and the preservation of records,
versions and the certification position. File layout, retained snapshots,
compression and shared blocks affect these numbers. The C API provides
neither cancellation within a native range call nor a result status for it.

[autoCompact](https://www.mongodb.com/docs/v8.0/reference/command/autoCompact/) schedules
a single pass or repeated passes. Disabling one pass and enabling another
creates a fresh control object. Completion of the old pass cannot clear the
new settings. Tests cover option changes, disabling, restart and shutdown.
The foreground and background commands share range selection. Scheduling,
contention and concurrent collection changes still need stress tests.

[fsync](https://www.mongodb.com/docs/v8.0/reference/command/fsync/) flushes committed
memtables under the native apply gate. Its optional write lock takes effect
under the catalog gate and pins the current generation's files. Capture the
whole directory with an atomic filesystem snapshot. Background compaction
can still change files. Each [fsyncUnlock](https://www.mongodb.com/docs/v8.0/reference/command/fsyncUnlock/)
releases one level. The last release resumes file deletion and wakes waiting
writers. Snapshot reads can proceed while writers wait. The lock belongs to
the store for the lifetime of the listener. Losing the issuing client does
not release it. Reserve a connection for unlock.

The issuing operation identifies the local owner in
[lockInfo](https://www.mongodb.com/docs/v8.0/reference/command/lockInfo/). Contending
clients have waiting entries with namespaces, connection identity, commands
and operation IDs. The live tests use a second client to inspect a waiter,
interrupt it with killOp and show that a later insert resumes exactly once.
A TCP test shuts down with a writer queued behind two lock levels and then
reopens the database. The queued write did not commit. Captures of idle
lockInfo responses retry the read briefly if unrelated background activity
is visible. They retain the actual idle BSON. Live contention tests inspect
the active lock records directly.

Write deadlines now reach the lock wait and transaction checks. The
reference also blocks updates, deletes and findAndModify with no matching
document. Timeout and interruption tests check that index build cleanup
retires owned groups, preserves builds joined from other commands and
leaves no partial indexes to resume after reopening. Finishing cleanup can
itself wait for backup release. Distributed coordination, native storage
failures, races during shutdown, restore workflows and diagnostics for other
internal locks remain open.

There are 981 compaction and 559 backup records in the two new deterministic
fixtures. These include bounded waits on CRUD, bulk writes, index commands,
DDL, validation and compaction. The driver checks also cover reads during a
backup, unique index enforcement and a cursor held over compaction.
WiredTiger can return ObjectIsBusy during a transition between background
passes. The harness retries that transition for up to five seconds, keeping
all other errors. All 56 fixtures regenerated byte-for-byte and replayed
38,844 cases. The 605 native tests and strict Clippy passed. The executable
`6abad09154dcf0f7f335eddb7659c7586a030f5fdd421bf0e751102386228405`
passed 6,375 live comparisons across 23 suites against 8.0.38 and ordinary
and Stable API restart checks with PyMongo and Node.

## Standalone listener lifecycle and administrative commands

[shutdown](https://www.mongodb.com/docs/v8.0/reference/command/shutdown/) validates
options, database and the actual TCP peer. Only a loopback client can stop an
unauthenticated listener. The command signals its own listener, closes the
request socket without a reply and interrupts active operations. The listener
also closes idle sockets, wakes backup waiters and joins client and
maintenance threads. Embedded command contexts have no authority to shut down
a listener. The subprocess test starts separate temporary directories for
Mako and MongoDB, forces shutdown while locked and reopens each twice. It
checks normal exit, durable records, index definitions and the absence of a
stale lock. Replica stepdown, router quiescence and authenticated privilege
handling remain open.

[dropConnections](https://www.mongodb.com/docs/v8.0/reference/command/dropConnections/)
validates host lists including bracketed IPv6 and port overflow. The
standalone has no outbound shard or replica connections.
[connPoolStats](https://www.mongodb.com/docs/v8.0/reference/command/connPoolStats/)
returns the corresponding empty histogram and counters. The driver verifies
the incoming connection survives the drop command.

[getLog](https://www.mongodb.com/docs/v8.0/reference/command/getLog/) reads bounded
global and startup buffers. The current events are connection lifecycle,
startup warnings and rotation requests. They omit command documents and
client metadata. [logRotate](https://www.mongodb.com/docs/v8.0/reference/command/logRotate/)
flushes the parent-managed stream. [rotateCertificates](https://www.mongodb.com/docs/v8.0/reference/command/rotateCertificates/)
has no certificate files to reload while the listener is plaintext. Owned
log files, TLS configuration, more diagnostic events, authorization and
replicated connection management still require work.

The server administration suite contains 853 exact command and frame
comparisons on the memory and durable backends. The new native listener,
interruption and buffer tests and strict Clippy passed. Executable
`778d37212a8af4debccc0ea1db6184ca0543a1a1d060eef54cace68b340376a3`
passed 2,051 live comparisons across six suites against MongoDB 8.0.38,
including PyMongo lifecycle checks and Node command discovery.

## Standalone listener statistics

`serverStatus`, `hostInfo` and `top` share command admission and discovery.
Each listener owns its metrics. Embedded connections keep their own registry.
TCP traffic is measured before and after compression. Command counters, write
results, cursor state, sessions and catalog totals use the current engine.
Catalog queries reuse the attached worker and a committed read snapshot.
The response identifies Mako and the actual storage backend. Host fields use
available Linux and cgroup data. Mount details are omitted.

The `server_status` fixture adds 287 stable replies and frames. PyMongo checks
dynamic sections separately, including a 15-operation namespace workload,
compressed traffic and exact changes in document and command counters. Node
checks discovery and cursor activity. All 58 suites regenerated identically
against MongoDB 8.0.38 and replayed 39,984 cases in memory. Native checks passed
614 tests and strict Clippy. The pinned executable
`5fb7bf6a2fbd70d82dd0b4ade8b7db422c8c55f3c5f090dfec6ed2d54e34a3df`
passed 12,967 live comparisons across 24 suites, including lifecycle, backup,
session and deployment checks, plus PyMongo and Node smoke with durable reopen.

Lock attribution and latency distributions are approximate. The listener
retains up to 8,192 namespace entries. Attribution during errors, bulk writes
and concurrent renames, rejected frames, full platform data, nested exclusions,
per-engine fields and deployment metrics remain partial.

## Standalone cluster settings

A disposable MongoDB 8.0.38 Community standalone accepted
`setClusterParameter` and persisted settings in `config.clusterParameters`.
Mako validates the same ten names, writes an ordinary indexed record in
one transaction and normalizes request values on read. Queries retain name
order and repetitions. Direct writes pass through the parameter validator,
including when user validation is bypassed. Explicit `maxTimeMS` remains
effective. The unauthenticated reference did not enforce a 1 ms cluster
default on the same scans that timed out with an explicit 1 ms limit.

The 1,059-case `cluster_parameters` suite compares ordered command and raw
wire replies, direct config changes, error ordering and failed writes.
It passed in memory and on Mako. The pinned fast build
`ac66d7d71704c9a2552c0c9a402a8c0efadbd7a38ffeaceb78ea6d72fc4edf17`
passed 2,845 comparisons across seven suites and driver smoke with durable
reopen. Node checked original Decimal128 storage and rounded values. PyMongo
verified BSON types after restart. Strict Clippy passed on the three affected
crates. Authorization, timing and effects in dependent features, tenant
visibility, replication and unusual catalog edits still need coverage.

## Feature version and structured encryption command admission

The endpoint reports `featureCompatibilityVersion` as 8.0. The parameter is
read-only through `setParameter`. `setFeatureCompatibilityVersion` checks
legacy command ordering, confirmation, phases and standalone write concerns.
MongoDB 8.0.38 rejected confirmed 7.3 and permitted confirmed 7.0 on a
disposable standalone. Mako reports `CommandNotSupported` for a confirmed
7.0 downgrade and keeps version 8.0. A local regression checks this guard.
Changing the catalog format, coordinating a cluster downgrade and disabling
incompatible features remain open.

`compactStructuredEncryptionData` validates request fields and reports
missing databases, absent collections, views and ordinary collections from
the active catalog snapshot. Encrypted collections and compaction of their
auxiliary state still need implementation.

The 1,398 new `feature_commands` cases passed on both backends. All 60
reference suites regenerated byte-for-byte and replayed 42,441 cases.
Native tests passed 619 checks plus strict Clippy. The pinned binary
`0b44c5bcd33bf86d5af79b57cd31452deb3275accbbcaa8b999ab2e30320d7e6`
passed 15,426 comparisons across 26 live suites and PyMongo and Node smoke
with durable restart. The inventory records 98 partial commands, 62 pending,
including 38 absent on the pinned Community standalone.

## Durable capped collections

Capped collections use a 12-byte durable insertion sequence as the record
suffix. Existing ordinary collections retain their physical keys. Point reads
on capped data use the ordered identifier index. The storage transaction
updates byte and row counters and removes old records from all indexes.
A uniqueness failure rolls back trimming. Reducing limits or increasing a
document's size defers eviction to the next insert. A single oversized row
survives. Reclamation includes the counter prefix. Older binaries reject
these new catalog options.

`create`, `collMod`, `collStats`, `$collStats`, `dbHash`, catalog counts and
validation cover ordinary capped data. A capped destination accepts
`$merge` and rejects `$out`. The 1,582-case reference suite checks stored
order, secondary index visibility, modifications, options, errors and cursor
batches on both backends. Local tests check rollback, reuse after restart,
cleanup and a safe error for changing limits on a view. A disposable 8.0.38
server terminated during the view test. That combination is excluded from
differential testing. It remains recorded in the reference defect list.

Strict Clippy and five focused tests passed. Pinned fast binary
`e3e4ddec360017b648d890ef23c12da73918674ef30643c828fff41ac41bb993`
passed 3,623 comparisons across six live suites and both driver smoke tests
with durable reopen. Tailable reads, clustered data, system namespaces and
concurrent eviction and DDL semantics need further work.

## Cloning and converting capped data

`cloneCollectionAsCapped` and `convertToCapped` copy into a new catalog
identity under the store gate. A cleanup marker precedes the first batch.
The final transaction removes the marker, publishes the new collection
and queues cleanup of the old identity on conversion. Temporary clones
are retired at startup. The replacement keeps collection validation
settings and builds only the identifier index.

Source rows may arrive in key order. Capped insertion uses the original
record generation and remembers the highest evicted generation, so an
older short row cannot reappear after a newer row has forced eviction.
Historical rows that lack generation metadata cannot fully recover order.
Copying holds the gate across chunks, which can delay unrelated writes.
More work is needed on simultaneous DDL, interruption, special namespaces
and distributed behavior.

Native tests passed 628 checks and strict Clippy. Tests cover failed
publication, interrupted copy and persistent reopen. All 62 reference suites
regenerated byte-for-byte and replayed 45,140 cases, including 1,117 for
capped copies. Pinned binary
`b673ffdeabaf44759348b1d3ead160b08ebb416a22eece52faed0382fb9dea5a`
passed 19,169 live comparisons across 33 suites and PyMongo and Node smoke
with durable restart. The inventory tracks 100 partial and 60 pending
commands. The 38 commands absent on the reference standalone remain pending.

## Database profiler and capped history

`profile` stores a level and optional parsed match expression per database.
The slow threshold and sample rate belong to the running server. Level 1
uses the filter when set and otherwise uses elapsed time and sampling.
Level 2 records all eligible operations. The timing check uses elapsed
duration before conversion to the displayed whole milliseconds.

Selected reads, getMore, inserts, update and delete statements, and catalog
operations write to an id-less capped `system.profile` collection. Creation
defaults to 1 MiB. Saved history survives restart, while settings reset.
A stale writer checks the collection identity. Backup locks suppress profiler
writes and sample errors do not change the primary reply. Authentication
and user management stay outside the capture allowlist. Sampled commands
may contain sensitive application data. Detailed execution metrics, slow
log integration, startup configuration, complete filter and truncation
semantics and special namespace handling remain open.

Both storage backends passed 1,190 profiler cases. All 63 suites regenerated
byte-for-byte on MongoDB 8.0.38 and replayed 46,330 cases. Native tests
passed 633 checks and strict Clippy. Pinned binary
`c2d72208165f63b77769899875d3e7460dd52d9b4c980952a22110ad688d8d3e`
passed 20,360 live comparisons across 34 suites plus PyMongo and Node
smoke with durable reopen. Live checks include application names, cursor
continuation and failed operations. The inventory records 101 partial and
59 pending commands, including 38 absent on the standalone reference.

## Role and privilege administration

The private role catalog uses record prefix 14. Ordinary CRUD and aggregation
cannot supply or retrieve these records. Create, update, grant, revoke and
drop use one transaction for graph validation, definition changes and removal
of dangling role references. Iterative inheritance traversal deduplicates
ancestors. `invalidateUserCache` acknowledges an uncached catalog.

The built-in role table comes from `rolesInfo` on 8.0.38. Regenerate it with
`tests/mongodb/builtin_roles.py <address> --write` against a disposable
standalone. The action list follows the `restored-0` case in `role_commands`.
The reference returns 169 action names after revoking one action from
`anyAction` and granting it again. A wildcard remains separately represented.

Both backends replayed 1,913 cases. Focused tests cover a 1,024-role chain,
a cycle, shared ancestors, rollback and cross-database cleanup on reopen.
Strict Clippy passed. Pinned fast binary
`da2483384270dd27b6d204753b9d88c82b5bd1609697191a4cc3864f8c17aac8`
passed 3,739 comparisons across six live suites and both driver smoke
tests with restart. Role administration alone does not enforce access
control. Authentication, user references, permission checks, distributed
invalidation, system collection behavior and ordering of complex grants
remain open.

## User administration and SCRAM verifier storage

Private records under prefix 15 contain a user UUID, role references,
custom data, origin restrictions and per-mechanism credentials. User and
role changes share transaction boundaries for reference cleanup. Database
deletion preserves authorization records. Each new password generates
independent random salts. The legacy SHA-1 password digest, SHA-256
SASLprep and PBKDF2 verifier derivation follow the two MongoDB SCRAM
mechanisms. Restricting a user's mechanisms retains the original selected
verifiers. Operation tracking redacts sensitive fields before cloning them.

The listener is still open. Any caller can modify users and explicitly
request stored credentials. Use only disposable accounts. Authentication,
enforcement, TLS, configurable iteration counts, Unicode normalization
edge cases, public system catalog behavior and distributed cache changes
remain open. The next step is to connect SCRAM negotiation and
`connectionStatus` to the private user catalog.

Both storage backends passed 1,381 user command cases. All 65 suites
regenerated byte-for-byte on 8.0.38 and replayed 49,624 cases in memory.
Native tests passed 640 checks and strict Clippy. Pinned binary
`d1b93e43356c089307ee5ea1abb6617d31797bc4a472489fa6c43e027f3d419f`
passed 23,655 live comparisons across 36 suites and PyMongo and Node
smoke with durable restart. Tests compare UUID and verifier properties
without recording random values. The inventory records 118 partial and
42 pending commands before adding the two omitted SASL commands.

## SCRAM handshake and connection identity

`hello` and the legacy handshake aliases support mechanism discovery and
speculative authentication. SCRAM-SHA-256 and SCRAM-SHA-1 share a per-socket
exchange with single-use challenges and an optional empty acknowledgement.
The server reads current verifiers during proof validation. The connection
retains the authenticated account name and UUID. `connectionStatus` reloads
its inherited privileges and verifies client and server origin rules.
Dropping a user and recreating the name invalidates earlier logins.

Authentication identifies a connection. The default listener still permits
anonymous commands. X.509 success, TLS, enforcement, resource and timing
audits, SASL extensions and complete session integration remain open.
Individual SCRAM payloads are limited to 64 KiB. The driver tests compare
the set of advertised mechanisms. Both orderings occurred across five
fresh MongoDB 8.0.38 processes.

Both backends passed 716 authentication cases. All 66 reference suites
regenerated byte-for-byte and replayed 50,340 cases in memory. Native tests
passed 645 checks and strict Clippy. Pinned binary
`c75955f51598e7f8d2d3e80247e2ba4dd92d7d2ec5f830a7be7af4734394f22e`
passed 24,378 live comparisons across 37 suites and PyMongo and Node smoke
with restart. Tests include both mechanisms, password and role changes,
legacy exchange completion, client isolation and authentication after reopen.
The [driver authentication specification](https://github.com/mongodb/specifications/blob/master/source/auth/auth.md)
also identifies `saslStart` and `saslContinue`, previously omitted from the
command inventory. The revised inventory has 122 partial and 40 pending
commands, including 38 absent from the standalone reference.

## Authorization and isolation on authenticated deployments

`--auth` activates privilege checks. `--noauth` remains the standalone default.
The localhost exception can create the first administrator or role in admin.
The server checks the peer address and rechecks that the catalog is empty
in the transaction that creates the initial entry. Setting
`--setParameter enableLocalhostAuthBypass=false` disables the exception.
Authentication restrictions use both socket endpoints.

The authorization layer resolves the identity, account UUID and current grants
for each request. It checks the complete batch before a write, follows nested
aggregation sources and views, restricts metadata visibility, and checks cursor
ownership and the original command again on getMore. Operation diagnostics
track the caller. Logical session records retain the user in the cache and
durable store so listing, refresh, end and kill can distinguish owners.
The resource matching rules use the [MongoDB 8.0 resource
document](https://www.mongodb.com/docs/v8.0/reference/resource-document/).

The focused access tests cover 11 policy scenarios. `bash scripts/test_mongodb.sh
security` exercises both servers with authorization enabled, including a
seven-role by 48-operation matrix, PyMongo and Node, and durable restart.
All 415 access-control checks passed. The same build passed 650 native checks,
strict Clippy, 25,379 live comparisons across 44 additional suites, and the
ordinary and strict driver smoke runs including durable restart.

The policy rejects commands without a mapping and ambiguous ordered fields.
UUID targets, access to system collections, view delegation, built-in and
custom role combinations, check ordering, race conditions and distributed
privileges still need wider comparisons. Error messages can be more compact
or more heavily redacted than the reference. Keep authorization partial.

## TLS transport and X.509 authentication

The standalone listener accepts `--tlsMode`, `--tlsCertificateKeyFile`,
`--tlsCAFile`, `--tlsCRLFile`, `--tlsDisabledProtocols` and
`--tlsAllowConnectionsWithoutCertificates` plus corresponding legacy SSL
flags. Transport defaults to disabled. TLS 1.2 and 1.3 use rustls with
AWS-LC. An enabled listener requires server and CA files. A client must
present a trusted certificate unless optional mode is explicit. A supplied
certificate still has to validate. Only a verified peer subject may select
the matching `$external` account. X.509 supports `authenticate`, speculation
in hello, logout, origin restrictions and the same grant checks as SCRAM.

Both mixed modes accept plaintext. A runtime change can promote allowTLS
to preferTLS and then requireTLS, including through `sslMode`. The TLS-only
listener never falls back to plaintext. `rotateCertificates` loads the
replacement server certificate, matching private key, CA and optional
revocation lists before replacing the active configuration. Existing
connections keep their transport and certificate identity. The status
command exposes the current server subject and expiry. A failed reload
keeps the previous configuration active.

The tests generate temporary key material in the container. They use
PyMongo, Node and direct TLS sockets with MongoDB 8.0.38 and Mako. They
check negotiation, SCRAM over compressed TLS connections, X.509 login
and role enforcement, untrusted and revoked client certificates, mandatory
and optional client certificates, renewal, failed reloads and restarts.
All 30 TLS comparison rows, 415 authorization checks, 653 native checks
and strict Clippy passed. The same binary passed 25,401 comparisons across 44
additional suites and smoke tests with both drivers including a durable
restart. The comparison now checks all three runtime names advertised
by setParameter help at this checkpoint.

System trust stores, password-protected private keys, OCSP, cluster
authentication, uncommon distinguished names, certificate chains and
error ordering need more coverage. Each PEM input is limited to 16 MiB.
Disabling all supported protocol versions is rejected at startup. The
`none` protocol setting cannot enable versions older than TLS 1.2. Timing,
concurrency and resource behavior are still partial. See the MongoDB 8.0
[transport settings](https://www.mongodb.com/docs/v8.0/reference/configuration-options/),
[client certificate configuration](https://www.mongodb.com/docs/v8.0/tutorial/configure-x509-client-authentication/) and
[rotation command](https://www.mongodb.com/docs/v8.0/reference/command/rotateCertificates/).

## Authentication settings and login metrics

The startup `authenticationMechanisms` list controls verifier creation,
hello discovery and explicit and speculative login. A disabled mechanism
stays disabled on connections opened after restart even if an existing
account has its verifier. Re-enabling it makes that verifier available
again. `enableLocalhostAuthBypass` is queryable and remains startup only.

The two [MongoDB 8.0 SCRAM parameters](https://www.mongodb.com/docs/v8.0/reference/parameters/)
are per engine. They accept counts of at least 5,000 at startup and
runtime. Changing them leaves existing verifiers unchanged. New users
and password updates sample the current values. The security section of
`serverStatus` counts negotiation requests, attempts, successful
authentications and speculative attempts by mechanism. It also reports
elapsed microseconds. Precise timing, abandoned conversations, monitoring
under load, more mechanisms and cluster counters remain open.

The in-memory checks cover isolation, connection reuse and verifier lifetime.
A fixed source snapshot passed 655 native checks, strict Clippy, 15 live
settings comparisons over four starts, 31 TLS comparisons, 415 authenticated
access checks, 25,517 comparisons across 44 additional suites and both
driver smoke runs with restart. The tests compare iteration counts and
login counters without logging keys or SCRAM transcripts.

## Standalone oplog batches

[MongoDB 8.0 applyOps](https://www.mongodb.com/docs/v8.0/reference/command/applyops/) accepts insert, update,
delete and no-op entries and a subset of catalog commands. A batch goes
through envelope, structure and access checks before execution. Nested
batches are limited to ten levels. No-ops are omitted from the result
array. Each data operation uses its own Mako transaction for the pre-image,
UUID check, validation, index maintenance and write. A later failure can
leave earlier writes committed. The comparison includes failed entries,
execution that continues after a failed entry, and final collection state.

An insert can replace an existing document. Updates support replacements,
legacy modifiers and version 2 document and array diffs. The implementation
bounds sparse array expansion to one million new slots per diff. Create
and drop resolve UUIDs against the live catalog. Creation can move a
conflicting collection to a temporary name to preserve its data. Access
checks cover cluster and namespace grants, UUID privileges and names
resolved during replay. The `serverStatus` regression compares operation
counters across application modes and the conditional
`opcounters.constraintsRelaxed` section for secondary application.

A staged build passed 658 native checks and strict Clippy. The 737
reference cases passed in memory, on persistent storage and over PyMongo.
The restart test checks UUID and unique index durability after a rejected
array update. The live checkpoint passed 26,258 comparisons in 45 suites,
including Node maintenance commands, plus 463 authorization checks
(48 for oplog grants), 15 authentication settings checks, 31 TLS comparisons
and the two drivers' smoke and restart scenarios. There are now 51,077
captured cases across 67 suites.

Direct system collection writes, binary diffs, cross-database UUID restore,
other UUID-targeted catalog operations, advanced metadata, concurrent
catalog changes, replication and transaction replay remain open. Avoid
testing secondary application of `collMod` against a missing namespace on
the shared reference. An isolated MongoDB 8.0.38 process closed its
connection during that probe.

## JavaScript expressions and predicates

The [8.0 scripting interface](https://www.mongodb.com/docs/v8.0/core/server-side-javascript/)
is deprecated upstream. The adapter accepts string and BSON Code bodies
for [$function](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/function/)
and [$where](https://www.mongodb.com/docs/v8.0/reference/operator/query/where/).
Predicates compile during query parsing and get the input document as
`this` and `obj`. Expressions compile on demand. The command scope owns a
lazy QuickJS context and each update, deletion or bulk-write statement
gets its own scope. The runtime uses the [rquickjs interrupt hook and
resource limits](https://docs.rs/rquickjs/latest/rquickjs/struct.Runtime.html).
It has no Mako, host IO or native module bindings. It shares the server
process and should be used only with trusted clients.

The tests compare BSON numbers, dates, object identifiers, timestamps,
binary data, regular expressions, script arguments, arrays and object
mutation. Plain numeric results are doubles. An untouched BSON document
can retain the original encodings. Reading a mutable child or changing the
document forces a traversal that preserves existing int32 fields when the
new value fits. The command tests cover type and scope errors, cursor
batches, find, count, distinct, validators, projections, updates, deletes
and bulk writes. Resource tests cover oversized results, cyclic objects,
stack and heap limits and interrupts in predicates, ordinary functions
and getters. An unbounded aggregation function on the disposable reference
exceeded the driver's socket timeout despite a short `maxTimeMS`. Shared
driver tests use finite work. In-memory tests exercise unbounded loops.

Remaining gaps include script helpers and stored code in `system.js`,
rare BSON encodings, long-running concurrent workloads, JS engine differences,
cursor scope continuity, and precise parser and stack diagnostics. Use
`--noscripting` to reject server-side code in the standalone server.
The authenticated suite checks the startup flag, rejection timing and
re-enabling scripting over a durable restart.

The 210 captured cases passed on both stores. The fixed source checkpoint
passed 665 native tests and strict Clippy, 12 scripting comparisons, 15
authentication settings checks, 31 TLS comparisons, 463 authorization
checks, 26,469 additional comparisons across 47 suites and the PyMongo
and Node smoke tests with restart.

## JavaScript group accumulators

[`$accumulator`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/accumulator/) shares the command's bounded
JavaScript runtime. The parser checks constant functions and argument array
expressions. Each group initializes with the key document or an empty object
for a scalar key. Accumulation evaluates arguments per input row. Batches of
up to 256 rows or 512 KiB keep mutations on the JavaScript state until the
batch flushes back to BSON. Spill records carry unfinished state. Restoring
a group queues the partial states for the merge function. The finalizer runs
when producing the result. Group-based buckets reuse the accumulator and
window expressions reject it.

The 230 new reference cases cover parsing, argument and result types,
exceptions, grouped and bucketed inputs, cursor batches and empty sources.
A separate test compares 600 rows with ordinary execution and a 4096-byte
group limit that forces spill and merge alongside native accumulators.
The replay corpus now contains 51,517 cases in 69 suites. Both stores passed
the new cases. The staged source snapshot passed 668 native checks, strict
Clippy, 16 scripting comparisons, 15 authentication settings checks, 31 TLS
comparisons, 463 authorization checks, 26,699 comparisons across 48 other
suites and the PyMongo and Node restart smoke tests.

Exact batch boundaries, memory accounting, script engine diagnostics,
concurrent interrupts and distributed merges still need coverage.

## MapReduce and standalone command coverage

[MongoDB 8.0 mapReduce](https://www.mongodb.com/docs/v8.0/reference/command/mapreduce/) and the lowercase alias
share a typed parser. Map, reduce and finalize bodies accept strings and BSON
Code. The command installs scope variables lazily and lowers its query, sort
and limit to a private aggregation. Each emit snapshots its key and value.
Grouping reduces values in reverse arrival order and can combine partial
states after spilling. Inline reads use one source snapshot and count the
encoded results array independently of the response envelope. The boundary
test covers 16,793,599, 16,793,600 and 16,793,601 bytes.

Replacement output publishes a complete collection with the existing
`$out` path. Merge and reduce use `$merge`, with reduce combining and
refinalizing matched rows. The same target parser supports authorization
and execution. The authenticated matrix checks find on the source, insert
and remove or update on the destination, explicit database names and
validation bypass. A separate startup test checks `--noscripting`.

All 842 captured command, operator and wire cases passed on both stores.
The staged snapshot passed 672 native checks, strict Clippy, 20 scripting
comparisons, 15 authentication settings checks, 31 TLS comparisons, 559
authorization checks, 27,541 comparisons across 49 other suites and both
driver smoke suites with restart. The 70 reference suites contain 52,359
replay cases. The inventory tracks 124 partially supported commands out
of 162. All 38 remaining command names are absent on the pinned standalone.
The discovery catalog counts additional command names outside this inventory.

Remaining work includes explain, exact JavaScript exceptions, variant and
nonbinary collation, large-value reduction and memory thresholds, common
stored functions, concurrent catalog changes, sharded output, and detailed
option, protocol and deployment audits. All inventory completion flags
remain false.

## Tailable reads on capped collections

[Tailable cursors](https://www.mongodb.com/docs/v8.0/core/tailable-cursors/)
track the last physical record examined, including a skipped or nonmatching
record. An initially empty source returns a closed cursor. A nonempty source
can remain open at EOF. Losing the saved position yields separate errors
for scanning and resuming after EOF. Each new capped collection allocates
record numbers transactionally, so unrelated inserts and rollbacks do not
consume its next record number.

[Awaitable getMore](https://www.mongodb.com/docs/v8.0/reference/command/getMore/)
subscribes before opening the read snapshot. It releases the storage gate,
transaction and cursor registry lock before waiting. A committed insert or
catalog change signals waiters on the collection ID. The wait checks for
cancellation at 20 ms intervals without polling storage. A generation
counter handles commits between the scan and the wait.

The 444 replay cases passed on both backends. Eleven live tests and a
Node cursor test check concurrent access, timeout, filtered wakeup, cursor
and session kills, eviction and collection invalidation. The staged build
passed 676 native tests, strict Clippy, 29,996 live comparisons in 56 suites,
559 authorization checks, 15 authentication settings checks, 20 scripting
settings checks, 31 TLS comparisons and both driver smoke tests with
restart. All 71 reference suites were recorded twice on 8.0.38. The
52,803 cases matched the saved fixtures byte for byte.

Remaining work includes exact historical record numbers after conversion
and upgrades, ordinary and metadata projections, byte-limit boundaries,
oplog behavior and disconnect handling.

## Faster iteration and isolated checkpoints

Use `replay tailable map_reduce js_accumulator` to load checked-in
fixtures by name. Command, cursor and wire traces and the largest tabular
fixtures are loaded by the tests that consume them. The same incremental
library profile produced a 78 MiB test executable here, down from 240 MiB.
A warm run of those 1,516 cases took 3.83 seconds inside the container.
All 52,803 stored replay cases passed on the smaller test executable.
These are measurements from this checkout and depend on system load.

The container wrapper's `--staged` option captures the Git index and the
recorded Lion revision before the test run, with an isolated Cargo target
and a read-only source mount. This lets the next change proceed while a
single build goes through `checkpoint SUITE...`. The first such checkpoint
passed all 676 native tests, formatting, strict Clippy, 4,903 comparisons
in 10 live suites, both driver smoke suites with restart and all 625 security
and settings checks. The long live matrix remains a separate milestone.

## Wildcard indexes and key-only reads

[Wildcard indexes](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/) and their
[restrictions](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/reference/restrictions/) are covered in two standalone
MongoDB 8.0.38 captures. `wildcard_indexes` has 1,713 comparisons for index
definitions, projection conflicts, builds, writes, and catalog operations.
`wildcard_reads` adds 2,115 for selected and hinted path scans, sorting,
pagination, numeric array positions and key-only results. Together the 73
registered replay suites now contain 56,631 cases.

The catalog retains the physical key pattern. Scan planning expands a single
wildcard field into ascending `$_path` and a value in the requested direction.
The index applies projections before walking nested objects and arrays.
Compound prefixes and suffixes, hidden and partial indexes, array restrictions
and long keys have tests. Distinct multikey paths persist in a separate
namespace under the index ID. Each SHA-256 key is checked against the full path.
Deletion preserves the multikey history. Rebuilds recompute it and the existing
cleanup queue reclaims retired paths. Native tests cover 258 distinct arrays,
long field names, rollback, reopening the database, rebuilding and cleanup.

A disposable 8.0.38 process aborted while changing incompatible wildcard
options. Mako rejects TTL and unique conversions before publication. A Mako
test verifies the catalog and data after failure and restart. That reference
operation is excluded from automated probes. The geospatial index suite now
removes its own database after driver checks, keeping unrelated sparse indexes
out of server-wide `validateDBMetadata` comparisons.

Exact explain and plan cache representations, broader predicate and sort
selection, numeric path ambiguity, write and aggregation planning, nonbinary
collation, and memory limits remain open. This checkpoint does not establish
full wildcard index compatibility.

Staged tree `76b3210bb` passed 682 native tests, formatting, strict Clippy,
20,552 live comparisons in 26 suites, four PyMongo and Node smoke scenarios,
durable restart and 625 security and scripting checks with TLS and X.509.
The inventory still reports incomplete coverage.

## Key-only results and equal-key sorts

The [returnKey interface](https://www.mongodb.com/docs/v8.0/reference/method/cursor.returnKey/) now returns selected
identifier, regular, sparse, partial, hashed and wildcard keys across the
tested scans. The reference returns an empty document for a collection scan.
The actual matched index key is recovered using the stored multikey value
and the original key pattern. Results cover forward and reverse reads,
pagination, sort, projection and option interactions. The `return_keys`
fixture contains 1,359 cases.

The `find_sort_ties` fixture adds 756 observations for equal keys, group and
modulo ties, short runs, reverse index scans and bounded heaps with skip and
limit. Find and aggregation now share the selection and ordering routines.
Use a unique final sort key when application order matters. Remaining work
includes metadata in key-only results, broader trials, spill tie ordering
and exact memory accounting. The 75 replay suites contain 58,746 cases.

The incremental runs against the pre-upgrade store passed both new suites.
The next storage checkpoint reran them on new catalogs as part of a combined
native and live comparison pass.

## Record addresses and natural order

New standalone collections use catalog version 5 with a 12-byte big-endian
insertion number scoped to each collection. The counter shares the storage
range and reclamation rules of the capped counters. A global incarnation
continues to identify locators and buffered records. The identifier tree
resolves point reads, including deep BSON aliases. Updates retain their
physical address. Reinsertions receive a fresh address. A forward natural
write records the original upper bound so that a yield cannot cause it to
revisit a replacement. Copying a sequenced collection to a capped destination
numbers the new rows in scan order.

Existing ordinary catalogs retain their original identifier encoding through
restart and index changes. Earlier capped catalogs continue using sequence
keys. A version 5 catalog requires the new executable. There is no in-place
rewrite of pre-existing rows. On error, Mako rolls back address allocation
with the transaction. MongoDB may consume numbers on failed inserts.

Storage tests include address rollback, repeated writes, rename, restart,
collection recreation and validation after counter damage. Both 96-case
record-order runs passed, including a four-start upgrade from the previous
binary `baf5f49a`. Separately, the incremental binary `a3c40ff4` passed
7,360 comparisons, Python and Node smoke tests and durable restart.

Staged tree `772b3d59d` (followed by documentation changes) passed 688 native tests, formatting, strict Clippy, 30,360 live comparisons in 38 suites, four PyMongo and Node smoke scenarios with durable restart, and 625 security and scripting checks including TLS and X.509. Full compatibility remains open.

## Find metadata and competing sorted reads

[MongoDB 8.0 showRecordId](https://www.mongodb.com/docs/v8.0/reference/method/cursor.showRecordId/) and the
[metadata expression](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/) are exercised with
three additional traces. The 78 registered traces now cover 63,252 cases.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| record_ids | 1,534 | `f7f3f27e13e331b9c8673c48c62c8f347626299ea3646bfb1aa7d894cdec8026` |
| competing_sorts | 784 | `fe7f94e8beb8bf72508e228fd64b1ad9adf3165a117032dc8953b2d6c9f63f4d` |
| find_metadata | 2,188 | `d30490eab667216a0560f50560eb949213d0ccb471be4221502e506cab6b9a77` |

New ordinary and capped collections supply the signed record number to
`showRecordId` and `$meta: "recordId"`. For legacy ordinary keys Mako omits
that metadata. Record numbers, the actual index entry and the sort tuple
survive the tested projections, batches, candidate trials and disk spills.
Projection tests include computed and nested fields, API strictness,
`returnKey`, array paths, hashed keys and wildcard keys. A Node driver
case checks BSON Long values, entry selection, update and reinsertion.

For eligible unhinted sorted finds, a bounded candidate can compete against
a second index supplying order. Tests cover the identifier tree and several
multikey range assignments. Selection preserves rows already produced by the
winner. The cache key includes the participating index identities and
multikey paths, and access statistics follow the selected index.

Gaps include numbering after failed writes, more than two eligible indexes,
merge and disjunction cases, plan invalidation, exact explain trees, resource
limits, nonbinary collation and specialized text and proximity metadata.

Staged tree `44b811c38` passed 697 native tests, formatting and strict Clippy.
Binary `58e09a70` passed 36,148 comparisons across 44 live suites, four
PyMongo and Node smoke scenarios with durable restart, and 625 security and
scripting checks including TLS and X.509. Full compatibility remains open.

## Aggregation source metadata

The [metadata expression](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/) now has a separate
2,016-case aggregation trace. All 79 traces passed a combined 65,268-case
in-memory replay in 256 seconds without a reference server. The
`aggregate_metadata.hex` SHA-256 is
`7220fc9a993c8aee61304c61ebc88b06b4b9335d72a653ffd750e2fc03513991`.

A computed projection that runs in the scan can inspect the record number.
Materialization drops that number. A projection after nonzero skip, limit or
sort receives the metadata carried by the input stream. Index entries and
sort keys survive the tested projections and sort spills. A direct identifier
lookup may omit both. The source tracks metadata dependencies through field
pruning and rejects a pushed sort-key projection without a sort.

Aggregation and find share the trial for competing filtering and ordering
indexes. Tests include metadata as nested expressions, the selected multikey
entry, hashed and wildcard scans, strict API errors, absent namespaces and
batch continuation. Other query plans, nested streams, text and geographic
sources, optimizer choices and limits still need differential coverage.

Staged tree `dbc3c1080` passed formatting, strict Clippy and 700 native tests.
Binary `be21363e` passed 27,255 live comparisons in 25 suites, four driver
smoke scenarios with restart and 625 security and scripting checks.

## Explicit locale-sensitive reads

The [8.0 collation options](https://www.mongodb.com/docs/v8.0/reference/collation/) and
[locale defaults](https://www.mongodb.com/docs/v8.0/reference/collation-locales-defaults/) govern comparison of
strings, including strings in arrays and nested documents. BSON field names
remain bytewise. The standalone reference reports version 57.1. The build
wrapper caches [ICU 57.1](https://github.com/unicode-org/icu/releases/tag/release-57-1) after checking
the [source archive checksum](https://sourceforge.net/projects/icu/files/ICU4C/57.1/icu4c-57_1-src.tgz/download).
A separate Rust crate owns the versioned C handles and checks lengths.
Locale options become immutable before sharing with another worker.
An operation scope restores the previous comparator on success or error.
Cursor continuations reinstall the original collation, including when
another request with different options was served between batches.

The query layer skips incompatible binary bounds and preordered sort plans.
A hinted scan can still fetch and check documents. Grouping, set equality,
membership and distinct keys use the same collation as scalar comparison.
A wire test compares the exact BSON strings produced by `$meta: "sortKey"`,
including ICU comparison bytes outside UTF-8. The first representative of
an equality class retains its spelling in the tested grouping and distinct
cases. The driver test exercises both strict and ordinary reads.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| collation_options | 1,016 | `e06c6b59d53daffc8c8aa5067d99c4a475999d28f321c48d45d2bfc4eff4ba5d` |
| collation_reads | 999 | `d99e97ee991cf53f1c9c33406a9789c03b495bcabfd3f4a7af1ca51306f564a1` |
| collation_commands | 964 | `261b0d108d70826e555333733dcd0705a2f911404753048f80d356a84296788b` |
| collation_raw | 126 | `ca0dcbcfebdc09e06ac566486c33d78fb7fd0d6a5de8461c7e21cd89866ed80e` |

All 83 traces contain 68,373 cases. The incremental binary `40b2fd10`
passed 3,105 new and 1,470 existing live comparisons, the Node collation
suite and four driver smoke scenarios with restart. Tests still need to
cover additional locale variants, mixed index eligibility, nested streams,
comparison memory budgets, caching, diagnostic plans, write options and
collection, index and view defaults. Stock ICU resolves Afrikaans to its root
rules. Mako accepts the locale identifier supplied by the reference, but
language-specific ordering there needs further review.

Staged tree `0aff019c5` passed 712 native tests, formatting, strict Clippy,
30,372 live comparisons across 23 suites, four PyMongo and Node smoke
scenarios with durable restart, and 625 security and scripting checks
including TLS and X.509. Full compatibility remains open.

## Locale-sensitive write selection

Single and multi-statement `update`, `delete`, `findAndModify` and `bulkWrite`
commands retain their individual ordering through retries, scan batches,
array filter parsing, mutation and result projection. A separate binary
scope protects immutable identifiers. Collection validators and index keys
are evaluated independently of the statement. The reference trace also
compares the cursor and counter field order in a `bulkWrite` response.

The 1,392 cases in `collation_writes` (SHA-256
`a61e557fdf057b2c8434a6b2f840a725ea660f8369e4c96147cb8112f8c3fe96`)
bring the 84 replay suites to 69,765 cases. They include unordered writes
with different locales, conflicting partial unique indexes, rejected
changes to validated fields, upserts, replacement identifiers and array
set membership. The incremental binary `50231252` passed these comparisons,
422 previous Python cases, two Node suites and four smoke scenarios with
restart. Remaining work includes collection and index defaults, concurrent
catalog changes, planner equivalence, error precedence, transaction
semantics and the resource audit.

Staged tree `df11c42fd` passed formatting, strict Clippy, 714 native tests,
32,497 live comparisons across 30 suites, four driver smoke scenarios with
restart and all 625 security and scripting checks.

## Secondary index collations

Explicit index collations use normalized ICU options in the durable index
descriptor. [Case-insensitive index rules](https://www.mongodb.com/docs/v8.0/core/index-case-insensitive/) determine
when a string comparison can use index bounds. The [partial index rules](https://www.mongodb.com/docs/v8.0/core/index-partial/)
also apply to equivalent filters and membership. The tested operations cover
ordered, hashed, wildcard, compound and multikey cases, selected mixed
collations, uniqueness, error payloads, raw index metadata and hints. A
wildcard path is always a binary field name. A regex checks source strings.
A hashed key cannot supply the original field for a late aggregation sort.

Catalog continuation batches use the stored descriptor. A rebuild restores
the creation positions of flags added by `collMod`. A separate durable test
reopens the store twice during partial-index changes. A per-thread cache
retains at most 16 immutable ICU handles. Tests check eviction, stale version
rejection, locale defaults and request isolation.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| collation_indexes | 582 | `bfed6a7b8a0b1d7d262f78ca47ea245b99f8dd5f0c841fc493f7777f0ed5b5ff` |
| collation_index_reads | 1,304 | `9121b95ff1a6a09578721b04b03a2be2e055260656e1c9eb93522bc69c765fc1` |
| collation_index_keys | 216 | `5b8fda0b239d40b63b29a9a81552f190ad3c58ca0039e950aab18ce4e7f46b9f` |

The 87 replay suites contain 71,867 cases. Incremental binary `96d3f3aa`
matched these 2,102 new cases and all 864 hashed definition scenarios
including the 48 English-locale cases previously omitted. It passed the
Node collation and rebuild suites and four driver smoke scenarios with
restart. Collection defaults, mixed-locale query planning, large keys,
build diagnostics, resource limits and concurrent changes still need work.

The first full replay found an automatic wildcard planner regression
for an empty object after excluding child fields. Matching wildcard indexes
again apply their own projection-aware residual predicates. Corrected staged
tree `fabb81c64` passed the 71,867-case in-memory replay in 315 seconds.
Its native checkpoint passed 722 tests, formatting, strict Clippy, 41,707
live comparisons in 42 suites, four PyMongo and Node smoke scenarios with
durable restart and 625 security and scripting checks including TLS and
X.509. The native binary SHA-256 was
`187ffe05b69f8cacf03a2f93e7aedc45c606755e039743be747651074e9f2e5d`.
This leaves the broader API and deployment audit open.

## Collection defaults and insert groups

The [create command](https://www.mongodb.com/docs/v8.0/reference/command/create/) stores a normalized default
collation. The catalog applies that ordering to the identifier tree and
secondary indexes without an explicit override. The operation tracks both
the requested comparison and the physical ordering of the identifier
index. This permits a binary query on a locale-sensitive collection, while
raw metadata describes the index actually used. A regex cannot assume
that a textual prefix is also a prefix of a locale key. A numeric
comparison can use the same ordered interval across locales.

The [insert command](https://www.mongodb.com/docs/v8.0/reference/command/insert/) prepares up to 500 documents or
256 KiB for one transaction. A validation or storage failure rolls back
the group before individual attempts. The command keeps each original
position, generated identifier and timestamp, and stops on the first
failure for ordered writes. It does not retry uncertain commits. Capped
collections execute individual writes. Reference probes of
[showRecordId](https://www.mongodb.com/docs/v8.0/reference/method/cursor.showRecordId/) distinguish pre-storage validation
failures from abandoned record reservations. Separate tests cover
duplicate and parallel-array errors, hashed indexes, capped eviction,
500-document boundaries, ICU keys with more than 8 KiB of common prefix,
identifier lookups after rebuilding and multiple durable reopens.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| collation_collections | 736 | `79f70683fb9569afbc3232adcd983c501ea739e8f7074c1f0b5c3b3b37bf839e` |
| collation_defaults | 2,680 | `182fc7cfb1638ce04ccc7639c10d4dca7a6922acdc4ed3e5b5fe6b4b4e4ae192` |
| collation_identifiers | 700 | `7a3b29806429a3e4c03f0985dcbbb4495cfe3f00834de0ffbb898b64234f2b6b` |
| insert_reservations | 764 | `be9db6b1480559ff4cad3280391d7a353718280d74650b1facacbd6fb728a150` |

Incremental binary `09ad1e0b` matched all 4,880 cases, the Node driver
collation checks in both Stable API modes and the four PyMongo and Node
restart scenarios. Remaining work includes view dependencies, mixed
bulk writes, interrupted and concurrent reservations, specialized
collections and additional option and planner interactions.

The 91 in-memory traces passed 76,747 cases in 335 seconds. The staged
checkpoint `f867d9065` also prevents retry after a commit or publication
failure with uncertain outcome. It passed 731 native tests, formatting,
strict Clippy, 51,900 comparisons across 51 suites, four PyMongo and Node
smoke scenarios with durable restart, and 625 security and scripting
checks. Native binary SHA-256 was
`938a5be606ea3e78923a0ecd8c11100ff943b7fe236e6026385df40aaeb8227a`.

## Collection identifiers, view defaults and planner diagnostics

The [create command](https://www.mongodb.com/docs/v8.0/reference/command/create/) accepts an explicit
`idIndex`. The catalog retains version 1 for binary keys, including
after an interrupted rebuild. An absent version in stored metadata
means version 2. Tests check the key, index name, version, option and
collation rules, ordered catalog replies and successful reindexing.

[Views](https://www.mongodb.com/docs/v8.0/core/views/create-view/) default to binary comparison
independently of their source. Creating or modifying a view checks its
dependencies in both directions. View expansion keeps the operation's
comparison rules and checks the physical key ordering separately.
The reference cases cover conflicting overrides, cursor continuation,
nested sources, `$lookup`, `$graphLookup`, `$facet` and
[`$unionWith`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/unionWith/), including empty inputs.
A durable restart also checks the view definition and its dependencies.

A rejected index hint can expose whether the planner already sorted
membership bounds. Diagnostic rendering preserves the supplied order
and repeated entries until that happens. Direct counts can fold a
singleton before binding the collection's default. Tests check both
spellings of a membership predicate, negations, hidden and compound
indexes, wildcard projections and missing hints. The original view
suite found 48 differing replies. Subsequent replay exposed eight
more for rejected wildcard scans. The error now records the paths
examined by that scan. This work leaves partial filter equivalence
independent of failed-plan diagnostics.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| identifier_options | 767 | `35b096ef7d96f30c333c46a689ce17ae7d237bca327ae137315305ad42993ee4` |
| collation_views | 296 | `ba09c8f8550bdc70ba52c9d2bf7094a05a2cfa4e5c9cdb9d03c4932d4ea254ce` |
| collation_view_reads | 3,780 | `319e45b137402c10bbe90fc707a8fb6f0c7e50f16200603fa323c4543f64d75a` |
| collation_joins | 1,512 | `b16a949963ab4900e34220d33a09701a7659a60788024408ed3467e18cb8d4f5` |
| membership_hints | 2,588 | `d4acb825736136ec83ef8f576e99b1e51a5e4c4e8dc6930de8d42e735f822e06` |

Open checks include view changes between batches, more deeply nested
foreign plans, index eligibility for nested element matches, cache
filters, malformed catalog entries and distributed behavior.

The staged tree `39f846d8d79154405cd60292ec600fd9308d6b3a` passed formatting,
strict Clippy, 742 native tests and 74,391 live comparisons across 75
suites against MongoDB 8.0.38. PyMongo and Node each passed ordinary
and strict restart scenarios. The same binary passed 625 authorization,
login, scripting and TLS checks including X.509 and certificate rotation.
Its SHA-256 was `245283862db7d033f0453000b9d69e818bc33d3671679b0b711018ea32c96126`.

## Output collation, cache identity and faster reference replay

[mapReduce](https://www.mongodb.com/docs/v8.0/reference/command/mapReduce/) applies the source's effective collation when
selecting and sorting input and grouping emitted keys. Output tests
exercise inline, replace, merge and reduce with an existing destination
or a new collection. [An explicit $merge key](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/) on an existing
destination requires a unique index covering those fields in the
aggregation's collation. A hidden index qualifies. A partial index
cannot establish uniqueness for the collection. Matching and update
expressions use the destination's default collation. Tests include
duplicate keys and output to views with and without input records.
[$out](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/out/) carries the destination's default into the replacement.

A plan's effective locale determines reuse. [Index filters](https://www.mongodb.com/docs/v8.0/reference/command/planCacheSetFilter/)
and [targeted clears](https://www.mongodb.com/docs/v8.0/reference/command/planCacheClear/) use the collation supplied when recording
the plan. Direct reads can omit a collection default. An aggregation
passes its effective collation to the source query. The distinction
is visible in `createdFromQuery` and affects which filter selects an
index. Driver checks cover filters, eviction and the shape of the
cache across direct and aggregate reads.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| collation_map_reduce | 516 | `ef4764784c6eb119c21979842195e6018cca32946a6caee8138092ca122bcb24` |
| collation_outputs | 906 | `0b4d2e9b9c9de4fbf032e7dd3f1ff62e009ba2badaedb28ec56fdbe2a7cb292e` |
| collation_plan_cache | 1,173 | `b557f886a2f76aa0f7dc08d111d6da8a3281c464d509183a85c17b3c713f4d33` |

### Replaying independent stores concurrently

`bash scripts/test_mongodb.sh replay --all` inside the development
container snapshots registered traces before invoking Cargo. This keeps
a running replay isolated from changes to the fixture files. Each trace
gets a separate in-memory store. Commands within a trace remain ordered.
The runner starts with larger traces and assigns work to up to four
workers. `MAKO_MONGODB_REPLAY_JOBS=1` selects the serial path.

A timed comparison used tree `7226edab691969563e635fa765ad6fb1193100d8`
and prebuilt test binary SHA-256
`f3f150295853512cb258cf173809d2ab5acf1089da1410d3e6bf4723bd22280f`.
Both runs passed the same 88,285 cases from 99 traces. Elapsed wall time
including fixture preparation and Cargo checks was 424.532 seconds for
one worker and 97.923 seconds for four. These figures describe a single
pair of runs on this host. Live driver, restart, storage and security
checks still run separately.

Remaining work includes concurrent cache changes, more unusual query
shapes, JavaScript engine differences and output sets larger than one
native transaction. Distributed output and failover are open.

The checkpoint on staged tree `224108f8feca05cfcce36da0dfc38075c162a7a4` passed formatting, strict Clippy, 748 native tests and 44,576 comparisons against MongoDB 8.0.38 across 50 live suites. The same binary passed four PyMongo and Node.js smoke scenarios with durable restart and 625 security checks covering authorization, authentication settings, scripting, TLS and X.509. Binary SHA-256 was `27eb220cf7870733b4c8164acf6e24f4fde27d770a60912e2fddf9b6968e45aa`.

## Clustered collections and storage catalog reads

[Clustered collections](https://www.mongodb.com/docs/v8.0/core/clustered-collections/) use the unique
ascending `_id` key for record order. The [create command](https://www.mongodb.com/docs/v8.0/reference/command/create/)
accepts the key specification, a custom name, collection collation,
validation and an optional expiration interval. [collMod](https://www.mongodb.com/docs/v8.0/reference/command/collMod/)
can change or disable expiration. The TTL worker seeks date keys up
to and including the cutoff. It checks the current collection and
expiration policy again before each batch. Restart tests cover stale
work after a policy change and reuse of a secondary unique value.

Catalog version 6 persists clustered options and the ordering of catalog
fields. Ordinary collections continue to use their original layouts.
A secondary index orders equal values by the physical identifier before
the existing record incarnation. Long identifiers use full logical
continuations through the local primary tree when storage requires
overflow addresses. The durable test inserts the first overflow record
between batches, restarts Mako, validates secondary entries, converts to
capped and deletes the last overflow record while a cursor is open.
Mako retains its own primary tree for lookup and recovery. Exposed DDL
counts, index statistics and validation distinguish this internal
structure from the user-visible indexes.

Find and aggregation metadata encode the clustered RecordId as BSON
binary. The reference samples include numeric equivalence across types,
nested values, collated strings, binary subtypes and generated Decimal128
inputs. Ordered scan and write tests cover natural directions, named
hints, duplicates, indexed ties, bounded sorts under mismatched locales,
upserts, deletion and continuation across index changes.

A capped copy retains the clustered definition and TTL. The copy tests
exercise the reference server's prefix skipping and retention of inserts
beyond the reported capped limits. Tailable scans require a majority
read concern on this collection type. They retain the last position
visited, including the first record beyond a scan bound. A missing
position produces the observed binary identifier in the error.

The internal `$listCatalog` pipeline source observed on MongoDB 8.0.38
supports collection and global catalog reads, including view definitions,
options and index metadata. Its authorization checks cover per-namespace
access and global access. Mako exposes local identifiers in place of
engine-specific names. This stage is tracked separately from the documented
[`$listClusterCatalog`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/listClusterCatalog/).

The eight new traces contain 7,316 cases. A replay of 95,601 comparisons
from all 107 registered traces passed with four workers in 116.43 seconds.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| clustered_collections | 565 | `0006e1b82e198913eacedbcbe9cb95835150ab5d54763fc19f2f6a82b95df1f9` |
| clustered_conversion | 328 | `bf41f415075eb1edcb745ad3ec4e9ba4dae43ade0003b9bfe01ff1ea731bdbda` |
| clustered_indexes | 1,049 | `c08161136440a7c5d70efbd99cc69d622966750b589b98588e0127e0715d5ca4` |
| clustered_reads | 1,404 | `4899795dce212be55998200c4c582faf99064075b4a781ee32145fe45f5692c9` |
| clustered_record_ids | 834 | `4dd29049144e200c635c597d57f2bdb0f309a8a9dd83d3e48743de0d2aa86fce` |
| clustered_tailable | 216 | `94e91dab65ee9664c03f85b27de1417fcac107b00f095310963835c2675464f4` |
| clustered_writes | 2,596 | `bbfad773bab3ec15b9c8a60d4df89f0040052c3be796e58e8994f6b27c83ac2d` |
| storage_catalog | 324 | `f991d5c7dab976ccc2ec8f65b20ddca5390f493a05cd5ae332e4bd73e7f65d63` |

Remaining work includes more explain shapes, precise storage accounting,
mixed index trials, exceptional record encodings, collated oversize keys,
system namespaces, concurrent copy and expiry races, arbitrary interruption
and replicated majority visibility. Time series buckets remain open.

The checkpoint for tree `10c51e9d5ab284b39b66d22789ce9e78b57889bf`
passed formatting, strict Clippy and 766 native tests. The 66 selected
live suites passed 60,571 comparisons with MongoDB 8.0.38. One nonblocking
`$collStats` command returned the namespace without storage counters.
The checkpoint resumed at that suite and all 140 of its checks passed
on the same tree and executable. PyMongo 4.18.0 and Node.js driver 7.7.0
passed four smoke scenarios with durable restart. The 655 authorization,
authentication settings, scripting and TLS checks passed as well. The
executable SHA-256 was
`b48df424c2bfcc5f12f2b3081fee28798ef80db63c3dd6515be57c9941735e2d`.

## Clustered scans, explain statistics and database metrics

[Find explain](https://www.mongodb.com/docs/v8.0/reference/command/explain/) now reports a clustered point
lookup, a bounded record scan or a collection scan. The scan starts at
a physical seek key and checks the opposite endpoint as records arrive.
[Execution statistics](https://www.mongodb.com/docs/v8.0/reference/explain-results/) include the first record
past that endpoint and preserve the difference between reaching EOF and
stopping at a limit. Filter placement, direction, sort, projection,
skip, spill and return-key behavior have standalone tests.

A direct clustered comparison consumes BSON record bounds. In numeric
order a clustered range can include NaN where a residual matcher would
reject it. Clustered reads, count, distinct and writes handle the same
comparison, keeping the original expression for planner diagnostics.
The replay caught 12 changed error messages from invalid hints before
this separation.

[dbHash](https://www.mongodb.com/docs/v8.0/reference/command/dbHash/) reads capped collections in natural
order. Uncapped collections use the identifier index. Each comparison
checks the local catalog UUIDs before comparing individual hashes,
the capped list and the overall digest. [dbStats](https://www.mongodb.com/docs/v8.0/reference/command/dbStats/)
and [collStats](https://www.mongodb.com/docs/v8.0/reference/command/collStats/) checks preserve logical counters
and the names of separately stored indexes. Live tests validate local
physical sizes. The memory adapter reports filesystem figures as
unavailable.

[dataSize](https://www.mongodb.com/docs/v8.0/reference/command/dataSize/) uses ascending record order for
numeric clustered identifier patterns and preserves that order when
stopping at a size or object limit. The isolated 8.0.38 reference process
stopped on an internal assertion during a bounded read with a non-simple
default cluster collation. That combination is excluded from differential
runs. A Mako-only regression checks error 96 when no compatible index
exists, then confirms the full size and a collated lookup.

The nonblocking `$collStats` driver check may see a busy namespace with
no storage counters. Only that precise result is retried, up to twice
before comparing the complete idle response. Native lock tests continue
to assert the busy response.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| clustered_explain | 1,520 | `832bc7a2fe48e0cac457d0e429467b3213475651d5e30ce7744f7d5275bcd03a` |
| clustered_bounds | 1,560 | `4e066706d11b506f9527842879d1f32c73aa5cd371681d678cee26b333678347` |
| clustered_metrics | 1,304 | `ab8301d78f6a32e3103faf3dce72a69f3d02a478938351af6bb424a87e089247` |

All 99,985 cases in 110 recorded traces passed on four workers in
112.21 seconds. Further work includes mixed index competition, collated
scan bounds, large keys and interruption under concurrent catalog changes,
cache details, all work counters and other explained commands.

The first native run passed 773 tests. A live comparison then found
a multi-delete that removed six of seven matching records after
yielding. Rechecking the remaining rows had lost the original clustered
bounds. Forcing a yield after every deletion reproduced the failure
in memory in 0.01 seconds. The cursor now retains the selected record
comparisons for its recheck, and the regression verifies the surviving
document as well as the count.

The corrected tree `c8f6c07c84ceed4e3ad48067c514543abc74a8c5`
passed formatting, strict Clippy, 774 native tests, 80,158 comparisons
in 63 live suites, PyMongo and Node durable restart tests and 655
security checks in 23 minutes 19 seconds. The binary SHA-256 was
`34b4580f8a86376f8a2558ce3af950c4ebe371a92ee2babcd4b35ec218aa0faf`.
The compatibility inventory continues to report incomplete support.

## Explaining counts and distinct values

The [count command](https://www.mongodb.com/docs/v8.0/reference/command/count/) and [distinct command](https://www.mongodb.com/docs/v8.0/reference/command/distinct/)
accept all three [explain levels](https://www.mongodb.com/docs/v8.0/reference/command/explain/).
Both use the current transaction, collection order and index catalog.
They report the input stream before a count or distinct result is
returned to the client. Planning leaves access counters unchanged.

A count can use collection metadata, a point lookup, an index interval,
a filtered scan or an empty plan. Execution tracks examined keys,
fetched documents, skips and early limit stops. Multikey trial
snapshots retain the rejected scans and the winner continues from
its buffered results. A distinct index scan seeks to the end of
each key prefix, ahead of trailing keys and record identifiers.
This also applies to the ordinary distinct command. A collated
scan can fetch original spellings from the collection.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_count | 2,196 | `34355fd53bb968e05393322fb6970fa1c54bddaa0be4446b9344be1b1ddd36c7` |
| explain_distinct | 2,230 | `806e383ca5ff6d9932172b8f4e9f098e5247c2ae8e4152dd2fffa544661e4ef9` |

Two ordinary single-field point scans can produce an `AND_SORTED`
alternative. It walks both streams in record order and fetches only
records that appear on both sides. The clustered order suffix takes
precedence over the local sequence number. The comparison checks
rejected plans, access counters, actual replies and work before and
after the 101-result trial budget.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_trials | 1,320 | `4539bbf7430f10868a5040eccb3503038a24c76db2f3d7000605a95434558561` |

An optional `MAKO_MONGODB_REPLAY_DIFFS=1` diagnostic prints the first
differing path in each mismatched case. The test still compares the
full ordered BSON. This localized discrepancies in intersection
filter order, score reporting and position of the rejected plans.

All 105,731 cases in 113 traces passed on four workers in
117.51 seconds. The first driver comparison passed 36,472 checks
in 13 PyMongo suites. Node verified plan shapes, examined counts,
index usage and strict Stable API behavior. A strict outer explain
allows a nested distinct command while a strict direct distinct
request returns code 323. Remaining gaps include other query
shapes, larger intersections, plan cache promotion, specialized scans, views, distributed
plans, plan identifiers, exact work counters and resource auditing.

Tree `461bcece88b9951cae5c5711adb1a2f8371ed30b` passed formatting, strict
Clippy, 781 native tests, 84,680 comparisons in 66 live suites,
PyMongo and Node durable restart tests and 655 security checks in
31 minutes 25 seconds. The binary SHA-256 was
`5150af607017cd91e2c21d06622faa7575a6dbbbd4e09cded34e0e26cb447b2b`.
The inventory still reports incomplete compatibility.

## Write explain and sorted selection

The [update command](https://www.mongodb.com/docs/v8.0/reference/command/update/),
[delete command](https://www.mongodb.com/docs/v8.0/reference/command/delete/) and
[findAndModify command](https://www.mongodb.com/docs/v8.0/reference/command/findAndModify/)
share statement preparation with their explained forms. The explain
path accepts one statement, applies it to transient values inside a
read transaction and reports simulated effects. It does not start
a write, publish cursor state, reserve an identifier, advance the
update clock or record index access. Planning and execution errors
are compared separately. A failed positional update can stop a
running scan after the first candidate.

A descending index can also supply the reverse order for a sorted
single write. The first differential run found a case where an
unnecessary blocking sort chose a different document with the same
sort key. The corrected path uses index order and the same trial
winner for eligible competing scans in explain and actual writes.
The reference tests compare the chosen row, remaining documents,
old and new images, rejected alternatives and scan counts.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_writes | 1,998 | `48724cef065c0a535f72f38ae51d0224e5df080262f2e8f2a9b5027708217914` |
| explain_write_sorts | 2,484 | `83b6d3a0c4ab04ac650bfbd28fd64e32029a144ca1d9aad0ba795f32d62a09c0` |
| write_selection | 1,302 | `5124b3b41a96dcac54b035cf74c87b8bf4e48fb5439a2fea31da03309d1ef89f` |
| explain_write_options | 2,028 | `9cb3078d7a7367e93ffd09479820bfa0d9440b65f284223c72d1b916f5cfc661` |

The memory backend replayed all 113,543 cases in 117 traces in
148.55 seconds on four workers. Focused live comparison now also
accepts 22 existing write suites. The new Node check covers strict
Stable API mode, dry runs, errors, index usage and unchanged data.
Gaps include view expansion, complex index competition, disjunctions,
specialized indexes, additional collation and metadata cases, precise
work counters, cache promotion, cancellation and distributed writes.

Tree `73bd05501077048d07171b4af8a8fdc91a84a9ad` passed formatting, strict
Clippy, 789 native tests, 68,072 comparisons in 69 live suites,
PyMongo and Node durable restart tests and 655 security checks in
50 minutes 32 seconds. The binary SHA-256 was
`0e9f6a871b4bc703d6854d9995a2c98f38394ad00bafeb07dcd505f9e4ef4381`.
The compatibility inventory continues to report partial support.

## Aggregate explain and independent replay setups

The [aggregate command](https://www.mongodb.com/docs/v8.0/reference/command/aggregate/)
now supports both the inline planning form and the outer explain
command. Strict Stable API v1 rejects the inline field, including
`false`. The nested command validates the type and bounds of
`maxTimeMS`. The outer command owns the deadline. Reference tests
include all three verbosity levels, direct driver requests, unknown
fields and malformed cursor, read concern and write concern inputs.

[Pipeline optimization](https://www.mongodb.com/docs/v8.0/core/aggregation-pipeline-optimization/)
can produce a single optimized plan or an initial query followed
by remaining stages. Both use the execution path's scan choice
and sorted trials. [Explain results](https://www.mongodb.com/docs/v8.0/reference/explain-results/)
report logical scanned keys, examined documents and returned rows.
A covered projection that feeds later stages can still need a
Mako record read to reconstruct the original BSON numeric type.
A remaining `$cursor` records index access even at planning verbosity.
An optimized pipeline does not. Streaming counts distinguish rows
returned by the query from rows consumed by the next stage.
Explaining `$out` or `$merge` collects a description of the target
without opening an output writer.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_aggregate | 2,988 | `37f71c36b9e98f78d9ec5215f9728bd83fa09831a4fcff5b7191b22a2506d428` |
| explain_aggregate_sorts | 2,520 | `2d0cdd2adc8efa1ec4977f3bd1e24c091511d69760946cebdd8243450513e5f5` |
| explain_aggregate_stages | 1,147 | `c2eb7ee88ae6d0d8e818959dab4982c663f7c1878045e78117c62db3fb0dd3fb` |
| explain_aggregate_options | 1,484 | `8cb6e69150ef64c6e4c3aac6d95796cd562f3d6fc4d274de6f07e2e679a55085` |

Memory replay can split a trace at explicit `freshStore` markers.
Opt in only when every marked setup reconstructs all necessary
state. Keep dependent commands in the same group. In one local run
this reduced the sorted trial replay from 65.55 seconds to 16.42
seconds. All 121,682 cases in 121 traces passed in 132 groups on
four workers in 155.74 seconds. The Node test covers ordinary
driver methods and 70 strict API checks.

Gaps include group and join plans, view and collectionless sources,
metadata and specialized indexes, batching and late errors,
exact memory and spill counters, and full cancellation semantics.

Selected live comparisons also accept `MAKO_MONGODB_COMPARE_JOBS`.
Parallel mode bounds the number of suites sharing one server pair
and splits the aggregation sort trials by independent schema.
Counts are combined only after checking that every group ran the
same reference version and binary hash. Serial mode remains the
default. A local benchmark ran 10,730 comparisons in 15 suites
using MongoDB 8.0.38 and Mako executable
`c0599d3b3964433e62bd8b965d5464d11026e51fb4accdc0503b62520b4b21dd`. All three runs
returned identical result records. Serial took 181.59 seconds.
Four workers took 146.33 seconds when the sort suite ran in one
group and 59.37 seconds when split by schema. These measurements
include server startup on a shared host and are workload dependent.

Tree `86e772abeb729f073f8d19c293807a61abef970d` passed formatting, strict
Clippy, 798 native tests, 81,800 comparisons in 83 live suites,
PyMongo and Node durable restart tests and 655 security checks in
16 minutes 4 seconds. The binary SHA-256 was
`4057fa698c5b791e1a214eb167114213a6baecc85800b0d6ba481364aadabf49`.
The compatibility inventory continues to report partial support.

The separate full integration run for the earlier revision
`5133b2329092e6b8ccb9690abeea90085710cacb` completed on December 19.
It passed 2,049,897 Python checks and 98 Node checks in 20 hours
49 minutes using PyMongo 4.18.0 and the Node driver 7.7.0. Its binary
SHA-256 was
`cebc02b178a16b77e0f07d585c59cdf7203f0e0383a2dc1d40a37ccf2ed88864`.
Coverage added since that revision needs separate verification.

## Explain on views, document streams and competing bounded scans

MongoDB 8.0 [view operations](https://www.mongodb.com/docs/v8.0/core/views/supported-operations/)
can expand a read into an aggregation on the underlying namespace.
The plan and command echo now preserve the views' pipeline order,
effective collation and applicable options. A collectionless
[`$documents` pipeline](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/documents/)
reports a queue, a projection, an unwind and a root replacement.
Explain uses the ordinary streaming producer for supported session,
statistics and catalog inputs. Stage counts reflect consumption
by the downstream operations. Index enumeration order can vary on
the reference. Filtered index statistics tests request enough rows
to observe all eligible entries before checking the counts.

Aggregation can try two bounded scans and a record ID intersection.
The candidate plans use the buffered trial output and the same sort
and fetch order as execution. A trial can finish loading a sort
before returning its first row. For a clustered candidate the
records examined include the first key read past a bound.
With different index and query collations, a scalar identifier can
still be usable for a point lookup. The shortcut depends on command,
sort, projection and storage layout. The first replay caught
regressions in clustered and count plans and metadata projections.
Separate eligibility checks and an additional cross-collation trace
cover those combinations. Small point lookup counters have the
BSON int32 type measured on the reference.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_documents | 588 | `95c015a903aa4c6c5d9135ab81d6ec7b338f249f015e7cdd2f318b7c2f1acd66` |
| explain_sources | 896 | `a46a3ad3d96eb6bd4b53cedbce27ef0e1b248627862304b645bef926e5217b64` |
| explain_views | 2,179 | `64fdef55bdeda650f41d93a6c4d01a4b7d9c9fb71c01e768617d0e4321d1952b` |
| explain_aggregate_pairs | 3,600 | `8849b988474f889576fbefb230a2805ceefce0447d325402ee628a159fb63158` |
| explain_point_collations | 1,008 | `be90f61c40915c82bbc8fbfe65e13727f2cb01552518fda3cf17793ebc5c2457` |

All 129,953 cases in 126 traces passed the memory replay in
142 groups on four workers in 143.93 seconds of test time.
The Node driver checks expanded `find` and `aggregate` commands,
document inputs, statistics and strict API rejection. A separate
36-suite live run passed 37,328 comparisons in 77.18 seconds.
Exact accounting for batches, changes to views during reads,
additional source options, count and distinct rewrites on views,
larger candidate sets, cache behavior and spill statistics need
further comparison.

Staged tree `2d04449067650bcc2247e3207fdec563cb57facd` passed
formatting, strict Clippy and 808 native tests. The executable with
SHA-256 `a00e2ac807ae2205a7c8b35ee8913b058f270d7cb5804738b680fc97e35e97ab`
passed 111,120 live comparisons across 107 suites, ordinary and
strict API restart checks with both drivers, and 655 security,
scripting and transport checks. The checkpoint took 19m07s.

## Parallel live checks and the fast development loop

Use the in-memory store and the saved BSON traces for the edit and
test cycle. To verify an exposed behavior, select its named suites
with `compare`. The default still uses the original serial order.
`MAKO_MONGODB_COMPARE_JOBS` controls workers for selected suites and
`MAKO_MONGODB_INTEGRATION_JOBS` controls workers for the independent
part of a full run. Use one worker to reproduce a shared-state issue.
For higher concurrency each worker group starts private databases
and clients. The full runner checks every suite name, count and
server identity, preserves ordered reporting and records per-group
results. Lifecycle and coordinated tests stay on the original servers.

Four runner tests passed on staged tree
`3e90a8eccaec145bd70e947c2e9f6449eabb86ac`. A separate
consistency check compared the ordered list of 917 independent suites,
their call signatures and all 125 report families with the serial
runner. The list includes a Mako-only check for the documented
intermediate document size reference failure. The regex allocation
suite splits its 60 cases among six workers when concurrency allows.

On the same test host, 17 selected live suites returned the same
5,572 checks against MongoDB 8.0.38 with one and four workers.
Elapsed times were 36.33s and 13.11s respectively. The binary SHA-256
was `21bfee81037cd40cb2f43dbb9266db066e3f9de278ed77022ed293b121b2eae0`.
This measures the selected suites only. Long resource tests, server
startup, memory limits and work on the shared host can change the
result for a full run.

## Group stages and index counts in aggregation explain

MongoDB 8.0 can run [grouping inside the query executor](https://www.mongodb.com/docs/v8.0/core/aggregation-pipeline-optimization/)
or use a separate [`$group` stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/group/).
The [explain output](https://www.mongodb.com/docs/v8.0/reference/explain-results/) distinguishes
the two. Mako now describes consecutive eligible groups in a
version 2 query plan. It evaluates their accumulators against the
selected input, drains blocking groups and accounts for early
limits applied to the resulting cursor. Projection dependencies
determine when an index can provide all the needed values.
A group that only counts matching records can use a bounded
`COUNT_SCAN`.

A classic group reports the canonical accumulator arguments and
the measured number of output rows. Memory estimates track each
accumulator's high water mark and output values. Spilling records
the number of runs, records and bytes written to local storage.
[`$count`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/count/) has a group and
projection in its stage description. [`$sortByCount`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sortByCount/)
includes the frequency sort. The replay checks logical plans,
physical group stages and output counts. Slot numbers, physical
instructions, work estimates and byte sizes depend on the engine.
Tests check their structure or range where exact comparisons would
depend on the implementation. Broader optimizer rules, distinct
index plans, spill behavior under load and error timing remain open.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_group_stages | 2,684 | `e2e6015efd3f4b2c6b5b1d6ff442283c81b4d5303d176865975606c757653d8d` |
| explain_groups | 3,144 | `554fdff96056b4c68784ea69c7cd0ab17a1a8e468a19fb5511853c52dec402b2` |

All 135,781 cases in 128 saved traces passed in 148 groups across
four workers in 179.10s of replay time. A separate live run passed
28,841 comparisons in 24 suites, including 192 group cursor cases
and the Node driver in ordinary and strict API modes.

Staged tree `9b12612dae5b64f9b9c014a31a6078a81658cfcc` passed
formatting, strict Clippy and 812 native tests. The binary with
SHA-256 `bc7a3f12845170b8ac7f806b5d135d60b600540e4a0161fb5390d26c7cd410d1`
passed 144,558 comparisons across 125 live suites, Python and
Node restart checks and 655 security, scripting and TLS checks.
The checkpoint took 21m26s.

## Ordered groups and distinct index seeks

The [MongoDB group reference](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/group/)
describes using an index to find the first or last value of
each group. Mako now selects a distinct index scan for eligible
scalar field keys, including a single field inside an object,
with no accumulators or a uniform choice of `$first` or `$last`.
Ordinary identifier indexes and non-multikey secondary indexes
can provide the grouping order. Compound scans preserve fixed
equality prefixes and the sort direction. A common seek cursor
moves to the next key, handles the last bound and checks index
identity when a saved cursor resumes.

The [optimizer](https://www.mongodb.com/docs/v8.0/core/aggregation-pipeline-optimization/)
can merge several ordered scans when a predicate selects
multiple equality prefixes. The explain tests cover the
`SORT_MERGE` branches, projection placement, the distinct
scan's key and document counts and the root replacement.
Execution tests verify the BSON values, ordering and cursor
boundaries. Mako can read the stored BSON to recover original
types even when the equivalent logical projection is covered.
The diagnostic stages describe MongoDB's plan and need not
correspond one for one to local storage calls. Broader plans
involving sparse, partial, multikey, collated and competing
indexes, detailed slot instructions and statistics under
concurrent catalog changes remain open.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_group_distinct | 2,822 | `c0a8a8148f95173a240f712fbe96c187231c37e2d98a278ea7b1bc484c4d2528` |
| group_distinct | 2,647 | `1b2b248112d0a9c1a3300b0bba1b4cf3a91ec83b1c3ea092e4bcbf4e91d9623a` |

Four replay workers passed 141,250 cases in 130 saved traces
and 198 independent groups in 178.78s. A separate live run
passed 50,787 comparisons in 30 suites, including Node driver
checks in ordinary and strict API modes.

Staged tree `080a5e3a65e0f7a35bd1ea06146e3aeca280b6e0` passed
formatting, strict Clippy and 816 native tests. The binary with
SHA-256 `30e422911070e5f2940c0f74ba34eeeaca15da99a42283a0df3a7308b70fd74c`
passed 168,984 comparisons across 135 live suites, Python and
Node restart checks and 655 security, scripting and TLS checks.
The checkpoint took 28m20s.

## Yielded delete predicates and repeatable full runs

A full driver run found a difference in a bulk delete that yields
between matching a record and deleting it. The access path had
compacted a constant expression. Reusing it during the second
predicate evaluation made a large array appear to fit the
expression memory limit. The scan now saves the bound predicate
before compacting constants. This preserves clustered identifier
type checks and the original memory cost on a retry.

The new in-memory regression failed before the change. All 13
deletion tests and strict Clippy passed after it. The release built
from tree `a913a7a9e4deba1237d81a00e926fc6923698cd1` with SHA-256
`d397e2af6321a84f5b0b53ffb0d06bb1eb35ec2aa03a6d6e211f19d7a3b943f0` passed
8,132 live comparisons. They cover delete memory limits, byte
caps, earlier commits, timed drains, clustered writes, write
selection and explain. These checks include 72 bulk and 72
ordinary delete memory comparisons.

Staged full runs can use `MAKO_MONGODB_INTEGRATION_RESUME=1`
to keep successful results for independent groups. The runner
checks the source tree, both executables, Python runtime, driver,
partition, suite names and order before accepting a result.
A failure is printed as soon as the worker reports it. Other
independent groups can finish. A failure prevents a passing
integration report. Fresh runs remain the default.

Six harness tests passed. On tree
`55caed0a85abb614b566e1a51e56cbca8ac87c25`, two groups covering
976 live checks were reused on a second run. Changing one saved
executable identifier caused just that group's 280 checks to run
again while the other 696 were reused. Ordered lifecycle and Node
driver tests still run on every invocation.

## Count and distinct explain on views

A [standard view](https://www.mongodb.com/docs/v8.0/core/views/)
is resolved before looking up a physical collection. Explaining
[`count`](https://www.mongodb.com/docs/v8.0/reference/command/count/) or
[`distinct`](https://www.mongodb.com/docs/v8.0/reference/command/distinct/)
now expands nested definitions into an aggregation on the source.
The command field preserves the unoptimized pipeline and the
effective collation. A count adds the user's filter, skip and
positive limit before counting. A distinct inserts a path
collector, unwind and set accumulator. The internal path expression
also handles numeric components, nested arrays, missing values,
collation-aware sets and validation of its literal argument. This
is an internal expression, outside the inventory of public operators.

A group inside the [query executor](https://www.mongodb.com/docs/v8.0/core/aggregation-pipeline-optimization/)
can consume the winner of a classic index trial. The executor
keeps buffered rows and trial statistics, then drains the winner.
The version 2 winning plan includes the group. The rejected plans
and individual trials still describe the original scans. Count
plans with a pushed skip or limit can read just the index entries.
A Node test checks both the expanded plan and the actual distinct
values as a set. Driver checks also cover the separate Stable API
rules for an outer explain and a direct command.

Further work includes larger candidate sets, additional hints and
collations, text predicates, concurrent view changes, exact physical
instructions and resource accounting.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_view_reads | 3,388 | `b814b1de33da2b2cbf7ecb1fd020cb28ae61f01497e2c2763823203667ced77b` |
| distinct_path_expression | 297 | `6001d8140e68d33dc08769ceb48fbc491568a0945adbcf0edd88ffd3fbc45ffe` |
| explain_group_trials | 2,520 | `86c737275d1e9a450da246ce84185d3f57e921ca8356484fb4e122fc72eb8fd1` |

Four workers replayed 147,455 cases in 133 traces and 213
independent groups in 257.78s. A separate live run of the three
new traces and the Node aggregation checks passed 6,206 comparisons
with binary SHA-256
`b1e1668418c8fcd22b95a870f73d62c5b200060903357d5a1ba146f07296725a`.

The first serial native replay exposed a fixture setup problem.
The view trace reused namespaces across 11 test groups. Resetting
the database at each boundary left all 3,388 requests and expected
BSON replies byte-identical. Both storage backends passed the
corrected trace. Parallel replay took 6.98s.

Tree `f25ab3ffac0b025ab89d511ac8f2e4df71f66b04` passed formatting,
strict Clippy and 823 native tests. Binary SHA-256
`62919b6dc096929110b9fc946aa25c5a609f218b08388f70065b279eb3a07e68`
passed 175,693 comparisons across 147 live suites, including the
bulk deletion and yield regressions. Python and Node clients passed
the restart tests. The security run passed 655 authentication,
authorization, scripting and TLS checks.
The checkpoint completed in 43m27s.

## Explain for mapReduce and indexed reads

Both spellings of [mapReduce](https://www.mongodb.com/docs/v8.0/reference/command/mapReduce/)
now share the translation used by normal requests. A read-only
execution evaluates the script stages even at query-planner
verbosity. The target stage is described without publishing
writes. Checks cover inline output, replace, merge, reduce, a
second database, scripting controls, authorization for input and
output and unchanged source and target contents. Script exceptions,
concurrent changes, spill behavior, view restrictions and output
options still need a wider audit.

[Find plans](https://www.mongodb.com/docs/v8.0/reference/explain-results/)
preserve the input projection syntax and handle the effect of
explicit batch sizes on direct lookups. Covered projections consume
matching index entries. A projection requiring the original document
still fetches it. The step-by-step executor retains error positions
and per-stage work counts for single and merged secondary scans.
Find and aggregate can both compare bounded candidates, an index
that supplies the requested order, and selected intersections.
Clustered scans account for the first record past the endpoint
when the executor reads it. A downstream group or sort can resume
the winner with its buffered rows.

Text bounds use hexadecimal collation keys. Count bounds can contain
raw ICU bytes inside BSON strings. A forced identifier scan under a
different collation retains the comparison as a document filter.
The trace reader keeps invalid UTF-8 bytes intact. Empty string
bounds use the first possible string key to avoid an empty
interval being reported as a nonempty count scan.

Further work includes additional index assignments, special index
types, positional and metadata projections, disjunctions, min/max,
cache state, concurrency and exact optimizer and resource counters.
Timing and server identity are excluded from deterministic comparison.

| MongoDB 8.0.38 trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_map_reduce | 2,256 | `45924c720b5cc0f02ee37b9bdf90498aaf7bbc3f7ad98436dafd943b6516fa04` |
| explain_point_projections | 2,592 | `5a73d85497939697328a53e5cbd90c3347eb3c9f78fa6b499d38a3ea12c4fd79` |
| explain_clustered_trials | 2,592 | `99a8dec670ca03e95a19935eff7dbd8df9054025c44a86c007276e428de8538e` |
| explain_collation_bounds | 1,872 | `010ac352264d2a6a80da4c3904dd751d4a0ad070710a01b5411396c9201ecf80` |
| explain_find_scans | 4,032 | `2e36851e7e0a81052ac9f112fdc15d0f4ef313e0112637dc3b1c9b96afea0bed` |
| explain_find_natural | 1,872 | `d5b87bdd3c790a9da0459b263eea6291da829866b7c4ef722fda6d62840a50af` |
| explain_find_trials | 3,200 | `aa9888495b2d8aa3ca11c1e41a2621ad6d6da60564ce77e78c36d6be15b74a97` |
| explain_find_sorts | 2,520 | `44a5f85a63b978c4003126c6f80c2016b888894e3602c80f7c4a3b3cf7dedac4` |
| explain_count_collations | 1,792 | `b21602de39a1855b92c4e7f575a82de972ee8227a04f8f548c7e7dc492e8a3b2` |

With these nine traces the in-memory suite replayed 170,183 cases
in 142 traces and 262 independent groups in 309.98s on four workers.
The new traces account for 22,728 cases. A targeted live run of
six suites passed 15,124 comparisons with binary SHA-256
`10e43cb4980efc898ad6dc9e1979329f0020ed8c77658f254285977f3b17a773`.

Tree `0c7a4db049827d03a4018a9d979c7aee7e94c403` passed formatting,
strict Clippy and 841 native tests. Binary SHA-256
`6d77ccdf7b37d3c895f4e36cf8147709f7f135b5472f131dd792e98b8c4b46ca`
passed 202,821 comparisons across 162 live suites. Both drivers
passed the ordinary and strict restart scenarios. The security
run passed 685 authorization checks, 15 authentication settings,
32 scripting checks and 31 TLS comparisons. The staged checkpoint
took 31m15s.

## Restoring a buffered foreign lookup

In the optimized full run of tree `55caed0a85abb614b566e1a51e56cbca8ac87c25`,
913 suites passed 1,996,371 comparisons in the parallel phase. The
remaining failing suite exposed seven differences at a buffered
lookup/unwind boundary. The run stopped before the sequential phase.
Both servers delivered the same rows and code 175, but Mako omitted
the outer getMore context on index restoration. A nested scan restores
the index after the outer executor has started. Marking that phase at
the foreign cursor boundary keeps the standalone cursor diagnostic
unchanged.

The new in-memory regression opens a one-row batch, drops the foreign
index, consumes 30 more buffered rows and checks the complete error
on the next getMore. It passed in 0.05s. A development binary with
the fix, SHA-256
`5f8ad6a4155401278ee704025731ddbc2d8373e9ecfb5e3308e339b64df37401`,
passed 846 live comparisons across seven cursor suites including all
120 lookup/unwind pin cases. The wider run uses a new executable
and its own receipts.

## Explaining facets, graph traversal and unions

Each [facet](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/facet/)
consumer has its own stage descriptions and input count. A stopped
branch can read fewer rows than another branch of the same stage.
The shared input remains bounded. Explain reports the graph traversal
options, including a coalesced unwind when it targets the output
path of [graphLookup](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/graphLookup/).
Foreign reads share the outer read transaction. Its scan releases
the visitor borrow after at most 101 documents or after a page
reaches one MiB, with room for the row that crosses the byte limit.
Continuation uses the last key, in either direction.

A [unionWith](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/unionWith/)
branch left unopened by a limit has no cursor measurements. A branch
that starts has an independent nested explain. The nested execution
statistics cover the full branch even when the outer pipeline stops
early, so explain can evaluate a branch again. In ordinary execution
the right stream opens only on demand. A match or single-document
transformation after a union moves to both inputs within the copy
budget. A downstream limit that expires simultaneously with an
earlier limit also closes the intervening stages.

The four traces add 6,946 cases. They compare ordered stage descriptions,
access paths, cursor and stage counts, spill indicators and branch
contents. Engine-specific timings and allocation sizes are validated
separately. The page-boundary tests exercise actual ordered results as
well as explain, with 237 ordinary or clustered rows including wide
documents. Further work includes larger spill and interruption cases,
foreign views with nested rewrites, correlated and nondeterministic
pipelines, and the ordering of nested errors.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_facets | 2,502 | `ccbc646d6508361954d3fa22f1cd38739b6fccf0f74ce98716e2aef23f61b0d0` |
| explain_graph_lookup | 1,992 | `95091c07351e249f71ad14a61f1a6d6abcde8ba90f31d40cf8b74f0e7adfb76a` |
| explain_union | 2,184 | `c816b00c11538727acd8985d66fa109a086bb9f7bc363586a9394d5919a1416d` |
| join_pages | 268 | `61e90a0ae866796dd9111e234f50267a879b2c908706af3b24e1e603c1286fb0` |

The incremental build with SHA-256
`1d6966d0f3c94859c8052172a947a1642ca58c7ba39362d1b50f7f236eef1e90`
passed 26,204 live checks in 16 suites, including Node.js in ordinary
and strict Stable API modes.

The serial native run caught duplicate setup identifiers in the
page-boundary trace. Each independent setup now has its own database,
including when the runner shares a store across trace groups.
Tree `bbf1a83a61e678d822d5b64bc5a1e32259a20b27` passed formatting, strict
Clippy and 850 native tests. Binary SHA-256
`70b1a91414ea002b686886c5b07c4c8249ce8fe8a7741303e2fda8d54e382d84`
passed 212,675 checks across 184 live suites against MongoDB 8.0.38,
both ordinary and strict driver restart scenarios, 685 authorization
checks, 15 authentication settings, 32 scripting checks and 31 TLS
comparisons.

## Foreign pipeline statistics and expression index bounds

The classic [lookup stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/lookup/)
now describes the foreign namespace, join fields, bindings, pipeline,
coalesced unwind and any filter folded into the join. Execution counts
foreign reads during plan selection and each subsequent pull. Reusing
cached results adds no scan. Exact matches followed by a count can
consume index keys alone. A plain join admits a preceding page limit
or skip when that rewrite preserves the number of rows.

A scalar ordered index can also constrain a field compared with a bound
constant in `$expr`. This includes inverted comparisons and the
per-row value supplied by a correlated lookup. The original expression
remains available for the final match. Bounds account for missing
fields in comparisons with null. The optimization avoids sparse and
multikey indexes and requires matching collation. More work remains on
compound comparisons, partial indexes, nested statistics, bounds for
non-scalar values and the exact number of index seeks.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_lookup | 4,404 | `6c0ef6d507f358147e5487fb13ee37be3cc3c9c46df0934b22c7fa23c2014da7` |
| explain_expression_indexes | 2,016 | `1f5d77a2af8a3f7f4ce20abb3930af0a2b5eb723a43c5ff509eb076ca917504c` |

The incremental build with SHA-256
`892ec584c0bf4d4b54a161104a6732efe62b19c674e1da97e3ed39167c287cc9`
passed 37,435 live checks in 30 suites including Node.js. The in-memory
adapter replayed 183,549 comparisons across 148 traces in 297 groups
in 226.55 seconds.

## Native equality joins

An eligible [equality lookup](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/lookup/)
can run inside a version 2 query plan alongside groups and other
lookups. The plan identifies a missing foreign namespace, a hash
join, a nested loop or an indexed loop. The logical stage shows the
join fields, collection and selected index. The physical tree uses
Mako slots and includes measured source and foreign work. A missing
left namespace produces an EOF plan. With an existing left collection,
a hash join reads the foreign input even if the left side returns no
rows. Ordinary cursors still defer the snapshot across a zero-sized
initial batch.

The hash table stores one row per input document and indexes scalar
keys under the active collation. It checks remaining document and
array candidates with the full predicate and emits matches in input
order. An indexed loop can seek separately for several local keys.
Classic foreign scans count keys traversed between those points,
including the first clustered record beyond a requested interval.
The primary and secondary count paths can consume exact key matches
without fetching rows.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_native_lookup | 3,168 | `3c8aef014b797dc448e91e270b4162fa3b1684959968c00e45e83e93e8aa9ff1` |
| lookup_join_results | 648 | `7c262f9109fa86391dd8429932a013838d85df7e6ecb9945eaa7e68262d02dfd` |

The result trace explicitly sorts the matched identifiers for
multi-valued indexed probes and chained lookups. Two reference captures
could return those keys in different orders. Other cases compare the
unmodified order and all cursor batches. Remaining work includes
multiple join cursors across catalog changes, combined multikey and
collation eligibility, physical slot detail, memory pressure, spills
and deeper view pipelines.

The incremental build with SHA-256
`9a0fd507fefda7842fc0fe365ed2034dab8a27a749322dbfd685d6539219980b`
passed 27,138 live checks in 29 suites. In memory, 150 recorded
traces comprising 187,365 comparisons passed in 311 groups in
250.08 seconds.

Tree `296ea3db7f81dc5aa511eb26f496b89fad09a414` passed formatting, strict
Clippy and 858 native tests. The same snapshot produced binary SHA-256
`abe83319d46cdd3cb10d9252ca92de4585393b2d78e709280852c4cb8d61090e`.
It passed 231,568 comparisons in 199 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Redaction, bucketing, gap filling and key filters

A match after [redaction](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/redact/) can supply a
second predicate before the redaction. The original match stays in place.
For example, an equality against a scalar can narrow the initial scan.
A missing field can become a match after pruning, so null and negative
tests cannot generally move. The rewrite checks nested logical clauses
and element predicates, including numeric paths. It retains the three
redaction variables in the plan and preserves constant expressions.

The [automatic bucket](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/) stage reports its grouping
expression, output and optional granularity. The [fixed bucket](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucket/)
rewrite uses ordinary group and sort stages. A [zero-size sample](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sample/)
does not demand a first batch. [Densification](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/densify/)
retains the typed step, bounds, partition paths and date unit. An output
sort is redundant only if the earlier sort supplies its key prefix and
no deferred partition can change the order.

A scalar ordered index can apply a [type](https://www.mongodb.com/docs/v8.0/reference/operator/query/type/),
[modulo](https://www.mongodb.com/docs/v8.0/reference/operator/query/mod/) or [regex](https://www.mongodb.com/docs/v8.0/reference/operator/query/regex/)
check to candidate keys before counting, skipping or fetching records.
The explain executor now keeps examined keys, keys passing the predicate,
and fetched records separate. It uses the same typed endpoints for
compound seeks and displayed bounds. A tight anchored literal can
dispense with a regex recheck. Multikey paths may need a document
recheck instead. Because different numeric subtypes can share an
ordered Mako key, reconstructing the typed value can still read a stored
row even when the [logical plan](https://www.mongodb.com/docs/v8.0/reference/explain-results/) is covered.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_bucket_stages | 3,072 | `9fa0b85791508fc9e950a5abc21bea79df2e86f9573926a42fe323958adcfce1` |
| explain_redact_filters | 1,284 | `31aa829a1654773994785312e21a76504c97e6e0674bdc197165a72991455893` |
| explain_densify | 2,304 | `304fefa02831bc252477ede0ad54500dc0f71292977a51b52dfabaa3d412b511` |
| explain_index_predicates | 1,600 | `e8061a8e8b2ecbe810265a9dcc603e7c50b1fe3d5c08df063db4ac2da90f5fa8` |

MongoDB 8.0.38 emitted some disjunction branches in different orders
between captures. The redaction tests still check those query results
and errors. Remaining coverage includes compound Boolean expressions,
sibling multikey fields, nonbinary collations, candidate trials, large
regexes, spill behavior and cancellation. Binary SHA-256
`ed6129606654e4a45f9e1f0621cbd7690e25a3cd70f59c9e5cf220024be3a5ec`
passed 51,990 live checks in 22 suites. The in-memory run passed
195,625 cases in 154 traces and 331 groups in 247.12 seconds.

## Window demand, sorting and cursor batches

[Window functions](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/setWindowFields/) and
[fill operations](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/fill/) now use the aggregation
sort path. The partition fields precede the requested sort keys.
This lets a matching index supply the order and makes a blocking sort
eligible to spill. Expressions used as partition keys are computed in a
temporary field and removed after the window. Explain preserves the
projection aliases and describes the generated stages.

The executor reads ahead until all outputs for a row are ready. A
bounded document frame can return early. A range ending at zero must
include ties, and reaching a new partition can complete the previous
one. An unbounded following frame can require the entire partition.
The next row stays buffered until the consumer requests it. This lets
a limit or a full cursor batch return before an error in later input.
Bounded document frames release expired history and rebase the positions
in ranked accumulators. Range history remains subject to the memory
limit. The tests check memory counter types, stage names, spill flags,
returned counts and cursor boundaries. The byte estimates for function
state and total memory depend on the executor.

A residual pipeline can read a single row from a larger query batch.
Explain now measures the scan that supplies those batches, including an
initial 32 rows, doubling subsequent batches and a 4 MiB byte target.
Candidate trials can already have buffered rows. Distinct scans,
native joins and group results observe the downstream stop condition.
The outer cursor resumes its own batch size after a native join. Group
output needs actual fields even when its input is a count-only stream.
Four older group and unwind cases caught that distinction in replay.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_windows | 4,176 | `0cc76d0ceefdb74d6487543e4d296c56064d3af128b1e7783da49026bb7eb105` |
| explain_fill | 1,812 | `ff5698c31e67b2103f07037de47b743720781e26f561b3980033b641a1be51da` |
| window_demand | 1,616 | `23b8d8a6baff317a7724d2e52215e12c80a6adc66beee396f6f8b62c8aba4ea5` |
| explain_cursor_batches | 3,000 | `9d360391be210797b4410edc1a444fe91c3c51db30baf7362ab3594b067e1c76` |

The in-memory adapter passed 206,229 checks in 158 traces and 352
groups in 279.59 seconds. The incremental binary with SHA-256
`4d5e9deae50ef246ed1ae4d6e4bc18780120f222ec3b6200276e91b972ee0653`
passed 46,203 live checks in 29 suites. The four traces also passed
after simplifying the pending-row check for Clippy. Remaining work
includes very large or nonfinite bounds, partition field collisions,
spilled window state, mixed-frame error timing, metadata sizes,
combined native joins and trial winners, and sharded sources.

The first parallel run on tree `6186bfe92efe73d7231a8be46e99a099c3bac442`
completed the Python comparisons, then passed two addresses to a Node
authorization client that expects one authenticated endpoint. The
shared client list now excludes the two clients run by the dedicated
authorization and TLS suites. The integration report records the
filenames. Running `compare node_all` independently exercised all 106
shared scripts against the same incremental binary in 120.62 seconds.

Tree `60d4c592afb2e5741849df7d17524b7db927363a` passed formatting, strict
Clippy and 874 native tests. The same snapshot produced binary SHA-256
`baf553bcfd7699d89497dc4ee43aa387d99b7cfc724826ba827443fb008fa7b8`.
It passed 255,925 comparisons in 219 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Text search through aggregation explain

[Text aggregation](https://www.mongodb.com/docs/v8.0/tutorial/text-search-in-aggregation/),
[the text predicate](https://www.mongodb.com/docs/v8.0/reference/operator/query/text/) and
[metadata expressions](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/) share a text index
plan across find and aggregate. The planner keeps the parsed predicate
before text rewrites, identifies compound equality prefixes, bounds
suffixes and accounts for partial index guarantees. It propagates score
dependencies from projection, ordering, groups and facets. A scored
query consumes the postings before returning its first score. The
unscored cursor can stop early, including when a later stage limits
demand.

Classic execution tracks term seeks, duplicate keys, fetched records,
phrase checks and residual filtering. The native group path renders
physical term scans, deduplication, joins and filters. It reuses the
fetched record during rechecks. The logical plan reports the index
version appropriate to each explain format. Rust replay and live
comparisons check the per-stage counters, including the native seeks.

Two independent MongoDB 8.0.38 captures produced the same 2,646 cases
in `explain_aggregate_text` with SHA-256
`32bf9fd34024337c482ada5c2c126f7eb62075640616f2f96892190d51cb1060`.
All 208,875 in-memory comparisons passed in 361 groups over 159 traces
in 282.99 seconds. The incremental binary with SHA-256
`87d20a4805f2a83caf7dac47a07813310173ca4cfaa9ada55df29a307aa1ffca`
passed 52,729 live comparisons in 26 suites including the Node.js
aggregation explain checks. Score ties can change the number of phrase
checks before an early limit. The repeatable captures exercise these
filters separately from unfiltered score limits. Remaining work includes
alternate Boolean branches, mixed metadata, view expansion, additional
languages and collations, resource failures and diagnostic counters.

Tree `d9bb99104416646a19e32c181e639675950f29d5` passed formatting, strict
Clippy and 876 native tests. The same snapshot produced binary SHA-256
`792482873c75b8cd86e60162f2cf22fc280037619104d861091d6aa059d1b680`.
It passed 264,262 comparisons in 225 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Mixed text and ordinary index branches

[Text predicates](https://www.mongodb.com/docs/v8.0/reference/operator/query/text/) inside a disjunction now
verify each branch before deduplication. A document rejected by a phrase
can still match an ordinary index branch. A qualifying document keeps
the first matching branch's position, score and return key. The matcher
also combines repeated scalar equalities, folds common predicates and
applies eligible outer bounds to an ordinary scan.

Find and aggregate explain use separate term and ordinary scan profiles.
The classic plans report duplicate checks, branch filters, fetched
records, already available documents and deferred fetches after sorting
or skipping. Group plans report the corresponding physical union,
deduplication, individual seeks and filter counts.
For a scored query with one ordinary branch bounded by both an identifier
point and another equality, the alternatives include the second index and
a sorted intersection. They consume the work budget left after the common
text pass. The tests compare scores, selected and rejected plans, partial
scan counters and empty inputs.

A whole-query trial can know that its buffered rows exhaust the cursor.
A score dependency does not add a document path to the cache shape.
Repeated scored queries can therefore change the last batch for a later
projection of the same input fields. Find and aggregation reuse the
collection plan cache and retain a bounded prefix of the results.
The comparison covers cold and warm reads, zero-size initial batches
and mixed return keys. Large trials, additional index choices, cache
statistics and eviction, complex Boolean expressions, locale-sensitive
keys and concurrent invalidation need further work.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| explain_text_or | 3,360 | `ae57560ce1dfce4fbd73de57fb41b226766e02d2d4c6d098aca6443d9478fb0a` |
| text_or_results | 1,584 | `0b88bb8fc13f0f44c56724c565ab6f1c37ed6c695b2b3f827405123d37fe2ff1` |

The in-memory replay passed 213,819 comparisons in 366 groups over 161
traces in 305.01 seconds. The incremental binary with SHA-256
`7644b4f825af035f7a086098d04bf77a862bdacccc4eadb416677a5e9ecea8f3`
passed 74,495 live comparisons in 36 suites. Node.js also checked
mixed return keys, the native grouped plan and rejected alternatives.

Tree `b79339882d12b69bfece85990b1f73227a6a27ca` passed formatting, strict
Clippy and 880 native tests. The same snapshot produced binary SHA-256
`ceb598003a4b7011d8584edc47cb1dcc66274aeb20c95aefbb2a6a0a0d16c8b6`.
It passed 270,565 comparisons in 228 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Proximity execution and search plans across commands

[Near](https://www.mongodb.com/docs/v8.0/reference/operator/query/near/),
[nearSphere](https://www.mongodb.com/docs/v8.0/reference/operator/query/nearSphere/) and
[geoNear](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/geoNear/) expand an index search in
distance order. An initial probe checks neighboring cells at progressively
coarser resolutions. The interval width then tracks how many candidates
reach their actual distance. Planar and spherical scans share a cell
budget algorithm with the key generator. They preserve distinct bounds
for binary planar keys, numeric S2 cells and legacy S2 strings. Compound
searches include scalar constraints on ordinary columns during density
probes and range scans. A planar suffix filter can fall back to inspecting
a packed array. A polar search clamps both ends of the latitude interval
before calculating its longitude expansion.

[Explain](https://www.mongodb.com/docs/v8.0/reference/explain-results/) now shows the chosen proximity
index, intervals, per-range fetches and index scans. The aggregation
cursor reports the rows a pipeline consumes separately from the rows it
reads into the batch. Count, distinct, update, delete and findAndModify
also share the measured search source for proximity and text requests.
Count can avoid an outer fetch for a mixed text union. Ordered writes
preserve the record and stop after the requested image. The write tests
verify unchanged documents on both servers.

The comparisons check the interval endpoints, inclusivity, buffered
and returned counts, index metadata, ordinary bounds and filters.
Physical cell coverings can differ. Each server must reconcile its
own scanned keys and fetched documents with the command totals. The
comparisons do not require identical cell lists or visit counts across
different storage engines. The Node.js driver checks both batch counts
at the date line and verifies that a simulated delete leaves both rows.

Two independent MongoDB 8.0.38 recordings matched for each trace.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `explain_proximity` | 1,822 | `d5668be038690a47b7041484efe8a70882ebead446c672e62e42bc9eb52e7a29` |
| `explain_geo_indexes` | 513 | `3564f59fbe22a33dbc20a28a95942110d4e77d2b3e356b07a2886f5241b8c499` |
| `geo_index_results` | 1,817 | `06830d2810253cd41486188f277bbe01b56f30cec0806d04696b97be24813cf6` |
| `explain_search_commands` | 1,098 | `d89657bd24c7a18d0aeea3e8ffbdfc7c629e239d032cd1c2de1403b33d681feb` |

Remaining work includes competing hinted and partial plans, general
multikey compounding, additional metadata and view shapes, concurrency,
resource limits, failure counters and tie ordering after a spill.
The adaptive width estimate uses the in-memory portion of the sort
buffer. Spilled candidates still participate in the final ordered merge.

All 219,069 cases across 165 in-memory traces passed in 393 groups,
along with strict Clippy. The incremental executable with SHA-256
`de3f88b7e36ace483b293481df637cd5724e9d125f435bf7caecc642c217f4da`
passed 96,961 live checks across 52 suites.

### Isolated Node diagnostics

An earlier whole run on tree `4c9edbdc685e9821e9c3718dfab1b69367d36e86`
finished the Python comparisons and failed decoding MongoDB's global
log in the Node diagnostics script. A standalone reproduction with
`raw_field_name_paths` followed by `getLog` confirmed that MongoDB
8.0.38 retained the bytes `c0 af` from a nested index path in a log
string. Strict PyMongo decoding also rejected this string. The shared
Node clients now run first on a fresh Mako and MongoDB pair. The runner
checks the server version and the actual Mako executable digest against
the Python run. All raw-byte comparisons and both drivers' strict
decoding checks remain enabled.

Tree `11b1b23d58989afbde179a50df0b2c80cff99f9f` passed formatting, strict
Clippy and 889 native tests. The same snapshot produced binary SHA-256
`2648c257ba69b494a591f54c6351faacd51c2171fddb668bf870c42af18bfab5`.
It passed 281,369 comparisons in 237 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Time-series catalog and collection lifecycle

[Time-series collections](https://www.mongodb.com/docs/v8.0/core/timeseries-collections/) use a clustered
`system.buckets` collection and a definition in `system.views`. Creation
installs the physical validator, paired view and optional default index in
one transaction. The logical name has no UUID. The physical name owns
the UUID and exposes a boolean clustered index flag. The logical index
key displays the measurement paths. The bucket index stores metadata
and both endpoints of the time interval. Name-filtered catalog reads
use the exact name to avoid decoding unrelated metadata.

[Granularity changes](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-granularity/) enforce both the
maximum bucket span and the rounding interval. Changes to expiry and
granularity require separate commands. Expiration metadata remains a
BSON long. The restart test reopens the collection, changes its window
and drops it in a deliberately aborted transaction, then verifies the
original window, UUID, index and view on another reopen.

The Node.js test checks the logical and physical names, index
statistics, catalog counters, validation, compaction estimates, UUID
preservation across `collMod`, paired drop and forbidden implicit
bucket creation. The three traces compare field order, API strictness,
diagnostics, cursor batches and state after rejected changes.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `timeseries_catalog` | 1,282 | `a860425c66fdc53eff6b92562d37789827297167f50f864f2baaed3b7a1d5d8e` |
| `timeseries_changes` | 1,123 | `739b57236cb9598ae23cbd8eefe102c7296ad4b6a920a6b1f3927ace58c67b0c` |
| `timeseries_diagnostics` | 652 | `e7a9e587c152a7b414cc85bb4c6eb66c90a58a2af4c13b4eb2a5259c8f3d9c96` |

All 222,126 cases across 168 in-memory traces passed in 396 groups
in 301.38 seconds. The incremental binary with SHA-256
`74b0a2b9de79b8493df27bf151473e65e19d8bf8d175f6e66c4572e61095156b`
passed 20,491 live comparisons across 29 suites. The catalog checkpoint
leaves measurement storage and reads, additional indexes, bucket
expiration, concurrency, access checks and distributed behavior open.
WiredTiger option strings are retained as metadata only.

Tree `6ee40220818f0ad179322d22e6ff4aa88c6bdcbc` passed formatting, strict
Clippy and 896 native tests. The same snapshot produced binary SHA-256
`642ac0136c60812069af3470a7df7f10fa638a2e2beeb5e0edc6171e9ba3b23c`.
It passed 290,036 comparisons in 253 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Time-series measurements and compressed buckets

Mako stores a measurement in the clustered bucket collection, sharing
the generated validator, index maintenance and transaction with other
physical writes. The insert path checks the time field before selecting
a bucket. The metadata key includes BSON types and recursively ordered
object keys. Missing metadata and null metadata remain distinct.
Measurement identifiers can be absent or repeated.

A bounded directory remembers the preferred bucket per collection
generation and metadata value after commit. Each append checks the
physical record under the write gate. A cold lookup bounds the search
by the bucket time interval and checks signed dates when the ObjectId
seconds wrap. Recursive extrema, changes of schema, time rounding,
count limits and late writes influence bucket selection. A new batch
is sorted by time within each bucket. Appending an earlier measurement
keeps committed offsets stable and switches to version 3. The
[expiration worker](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-automatic-removal/) checks the whole
window and the latest stored measurement and removes the bucket
and index entries in one transaction. A durable restart test crosses
multiple expiration batches, appends to a reopened bucket and retains
a future date outside the ObjectId range.

The [BSON Column format](https://raw.githubusercontent.com/mongodb/mongo/master/src/mongo/bson/column/README.md)
defines scalar literals, packed integer differences, missing values
and interleaved reference objects. The reader accepts version 1
document columns and version 2 and 3 compressed columns. It retains
the decoder position across cursor batches and skips unneeded columns
for projections. The writer uses subtype 7, type-specific differences,
scaled doubles, packed words, repeated runs and literal nested values.
Packing choices can differ from MongoDB's encoder. The interoperability
suite transfers real buckets between the two servers in both directions.
It checks ordered BSON after explicitly selecting fields, including nested
interleaving, sparse values, late writes and a thousand-row run.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `timeseries_unpack` | 172 | `925c912043cde017ec8d216fc327dd0440b8a7984f0ff083f74c15a95aef457b` |
| `timeseries_measurements` | 700 | `bda46dc575881169c0039750952fa54f807d071bf54b3ccc3790cdaef0e1d6d7` |
| `timeseries_reads` | 607 | `62a52de235c5e2aac186ae7def2c0c132f62e0245502d5f79e001ea61ddf3830` |

The initial live run at SHA-256
`d0eb722597a6c23f10f3c6c04ef590cda0a84a5a0d7fa303f29989c007fbbbc8`
passed 27,323 comparisons in 37 suites including 4,712 interoperability
checks and a shared Node scenario. A later durable test retained all
160 measurements from four concurrent writers. Aborting a transaction
after a bucket rewrite and a new bucket insertion restored the prior
snapshot. The date tests also found a signed ObjectId conversion
difference in `$toDate` for seconds past January 2038.

A subsequent index test exposed a snapshot read after the first
staged write to an existing bucket. Bucket rewrites now use the same
transaction-aware record lookup as batched deletes. The durable
regression appends to four existing buckets in one request.

Remaining work includes secondary indexes, query and explain pushdown,
updates, deletes, mixed bulk writes, large-document rollover, cache
eviction, more compressed shapes, unprojected field ordering, malformed
buckets, partial TTL indexes, sharding and replicated behavior.

All 223,605 cases across 171 traces passed on the in-memory backend
in 307.37 seconds using 399 groups and four workers.

The preceding full driver run completed on tree
`1d05838c0fd511105772d1f98fc072e6d1224cab` with binary SHA-256
`ae8f5fdcdfc06544e938ebfdf7d83949004826376ac28f4a38407f88c00253fa`.
It passed 2,270,388 Python comparisons, 106 shared Node scripts and
109 Node scenarios from 02:08:52 through 03:49:12 UTC on December 20.
This run includes the fresh Node server pair and precedes the
time-series extensions. It used eight independent workers.

Tree `715f75bda6cdb225c266ad9298a1941833334692` passed formatting, strict
Clippy and 908 native tests. The same snapshot produced binary SHA-256
`c86ed17edad6891fe66cdd96d305644ca612d80080c98f026d7a3aed3b963dd6`.
It passed 323,226 comparisons in 270 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Time-series secondary and partial indexes

The public interfaces follow [Time Series Indexes](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-index/)
and [TTL Indexes](https://www.mongodb.com/docs/v8.0/core/index-ttl/).
Metadata paths map to `meta` on a bucket. Ordered measurements use
`control.min` and `control.max` in ascending order and the reverse pair
for descending keys. A stored logical specification preserves measurement
keys, filter syntax and options through listing, cursor continuation,
modification and removal. Grouped builds share physical catalog state,
progress tracking and rollback with ordinary indexes. A failed build
leaves its sibling indexes unpublished.

A partial filter can combine metadata with conservative tests on bucket
extrema. Reads retain the original measurement predicate after unpacking.
The matcher compares internal operands in BSON order and passes through
arrays for further checking. The TTL test uses two partial indexes with
opposite directions, signed time boundaries, a hidden index and a durable
reopen. Expiration waits for the whole bucket span.

The reference can return two top-level `$and` fields when metadata and
measurement predicates each need their own conjunction. The persisted
predicate uses one encompassing conjunction. The response encoder can
expand just these generated catalog replies into repeated BSON fields.
The live driver test checks the raw fields in the first batch and on
`getMore`. Incoming document handling is unchanged.

Indexed measurement paths reject arrays with code 5930501. A failed
unordered group can leave earlier buckets committed. After a confirmed
rollback, a second pass tracks input positions and checks physical
buckets in order without keeping the expanded measurements from all
buckets at once. Uncertain commits are never retried by this path.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `timeseries_indexes` | 1,786 | `1b3318c04f6791a2eedbb6a64836a95508f30820fb927514d0f66d59e3605306` |
| `timeseries_index_changes` | 744 | `3fe9f2bbd6d521599fe98b270c49d967b34856241b6a1489562c8c607aa38771` |
| `timeseries_partial_indexes` | 757 | `8748c7f503e17dd8f8f0853289789f93a20df82fc751cf1c17c0ecefc8363274` |

The initial live run passed 33,664 comparisons across 45 suites at SHA-256
`d264d31bc8112f0daa4c00e8ba88d2127107d8fc567b6cd64c25fe77aa96abf8`.
With the catalog response changes, SHA-256
`f9018a9ca7ef6168ec30763f72ba4c600f3d3afae41b69536824031ae4581f4c`
passed 12,642 comparisons in 12 suites against MongoDB 8.0.38. These
include 106 build checks, 4,712 interoperability checks and shared Node
operations. The four-worker in-memory run passed all 226,892 cases in
174 traces and 402 groups in 322.05 seconds.

Further tests should cover measurement geometry, physical index commands,
build recovery, mixed schemas, collations, plan selection, TTL scheduling
and concurrent catalog changes.

The full driver comparison on the earlier compressed-measurement tree
`c92a2dc7d44c17790ceb2830ae97c9ed61eef9be`, binary SHA-256
`b8fded6ec34181b7996bc559ee16d8b41cb72ec21acdc43a72c91cd075eccf9f`,
passed 2,279,636 Python comparisons, 107 shared Node scripts and 110 Node
scenarios against MongoDB 8.0.38 in about 101 minutes on December 20, 2026.

Tree `8b79d22c5e5e2e84f90c3396527c2842d124a686` passed formatting, strict
Clippy and 916 native tests. The same snapshot produced binary SHA-256
`5d136190855cb3c4fa886335299049321cc90ef345cddb68b6b8673911f07b28`.
It passed 331,174 comparisons in 281 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Time-series updates, deletions and mixed writes

The [8.0 time-series limits](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-limitations/)
and the [update](https://www.mongodb.com/docs/v8.0/reference/command/update/),
[delete](https://www.mongodb.com/docs/v8.0/reference/command/delete/) and
[findAndModify](https://www.mongodb.com/docs/v8.0/reference/command/findAndModify/) commands
guide these checks. Updates require a metadata field, a multi update
and a modifier limited to metadata. The adapter checks source and
destination paths, rewrites the predicate and modifier for the physical
bucket, and counts measurements for both matched and modified totals.
No-op changes and repeated commands retain the distinction.

Deletes translate metadata and scalar filters to bucket candidates.
Bounds on internal scalar comparisons use full BSON order. The original
measurement filter still selects individual rows. Metadata-only multi
deletes can remove complete buckets. Partial deletes retain the bucket
identity and window, rebuild extrema and columns using collection
ordering, and refresh index entries atomically. A conflicting writer
causes a recheck of the selected record, its incarnation and original
bytes. After a direct mutation a subsequent insert can search for an
archived bucket if there is a usable ordered time index with the
appropriate metadata prefix.

The `findAndModify` remove path returns the projected preimage.
An invalid hint can report a physical namespace for standalone commands
and the logical namespace for `bulkWrite` and `findAndModify`.
Continuation tests check the bulk cursor namespace, every reply batch,
Stable API parameters, errors-only results, ordering and final contents
across ordinary collections and both kinds of time-series collection.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `timeseries_updates` | 467 | `782487fb0c5ec9905017c019d857007811f4b611fac86de5ee00f86ae099ddd3` |
| `timeseries_deletes` | 1,829 | `0658f9064be8bde0a1f30d36db4b88799d7c7305c73ecc0dab4cc8a0e0d202a2` |
| `timeseries_bulk` | 572 | `7a2f6aa2f714fac942733d5f5444822da2cf1c11ab23216d0a841cd8bf920c76` |

The in-memory run passed all 229,760 cases across 177 traces and 405
groups using four workers in 396.11 seconds. SHA-256
`4301dd79cda3bc78409313320ec723387b588b6bf9eeb29b85bf8cd9b112de21` passed
48,717 live comparisons in 44 suites including shared Node operations.
The durable contention test passed its first run and 24 repetitions.
Two concurrent removers returned 20 preimages while two writers
applied 16 metadata increments to the same bucket. After restart,
all 60 survivors and the three indexes matched the expected state.

Remaining work includes more complex positional modifiers, projections,
geospatial filtering, malformed and closed buckets, catalog changes
during writes, interruption and replication.

Tree `7688274b4cec4ff46d98e461fbd451ec269917f0` passed formatting, strict
Clippy and 923 native tests. The same snapshot produced binary SHA-256
`cd148843ec6f7f6891e26f14b0fc3b6a269df51220b6305519cc75e6dc486ac7`.
It passed 349,313 comparisons in 296 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Geospatial time-series reads, indexes, deletions and counts

The [time-series limitations](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-limitations/),
[`$geoNear`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/geoNear/)
and [`2dsphere` indexes](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/geospatial/2dsphere/)
describe the public interface. A measurement key maps to a physical
`2dsphere_bucket` key. A bucket containing several points gets a covering
of their combined S2 region. Key generation handles old and compressed
columns and checks for invalid coordinates and unsupported geometries.
The index build tests include rollback of a valid sibling when geometry
validation fails. Full validation checks key counts after writes and
selective deletes.

A region predicate can narrow the bucket scan before the original
measurement predicate runs. All branches of a disjunction must have
a necessary condition before it can restrict a scan. The planner can
select a spherical index for positive region filters on reads and
writes. The ordered bucket ID suffix uses the input position so that
processing metadata groups separately preserves the order in which a
batch opened its buckets. This affects unhinted scans and preimages.

For a measurement location, `$geoNear` checks region and distance after
unpacking and uses the existing bounded sorter. Metadata-only matches
can precede this calculation. A metadata location instead uses the
proximity cursor on the physical index. Tests cover legacy and GeoJSON
points, distance bounds, multipliers, ties, hints and invalid options.

Without a residual event filter, a leading count or a single constant
sum over a null key can read `control.count` on compressed buckets and
the number of time values on version 1. A leading limit can bound
both the bucket scan and the final measurements. Residual predicates,
skips and projections have separate cases.

| Trace | Cases | SHA-256 |
| --- | ---: | --- |
| `timeseries_geo_indexes` | 1,156 | `1a268bff9ef4136c693609350f2cffa7383cf3f665d56543737fb3abaffdd9ae` |
| `timeseries_geo_near` | 916 | `3ad8c57337020ddbfdd303e96437cdc4f59193076bad8b8271007017ae4afdae` |
| `timeseries_geo_reads` | 1,855 | `8f3526b344e8eae8d1687fa74fa5eca934d7e660bed3dfc43ca4c52b2b915d67` |
| `timeseries_counts` | 886 | `011dee89d10df90b310243920178d67deac27bfaba9128b4dfdc0febe3b1ce0c` |

The focused replay passed 9,964 comparisons in 25.53 seconds.
Four workers replayed 234,573 cases across 181 traces and 409 groups in
328.55 seconds. Binary SHA-256
`81ffb12316f81c70af7661130134beab897a082234dd2353173606ab1537925d`
passed 41,560 live comparisons in 37 suites. The Node driver check
inserts a late point, compares distances to the nearest millimeter,
checks region membership and counts, deletes through an index and
validates its physical keys.

Remaining work includes tighter bucket filtering on unindexed columns,
geometric boundary cases, additional compound index choices, more
general aggregation rewrites, spill diagnostics, interruptions and
replicated behavior.

The full driver matrix for the earlier write snapshot
`4737cc86738d87f6fdac0aff853ee01dedbee91e`, binary SHA-256
`3c5abd095b7542515f9dedd71ed1ba85e64c6170e680fc6d7533dbb84039c9c8`,
passed 2,285,897 Python comparisons, 107 shared Node scripts and 110
Node scenarios in about 100 minutes on December 20, 2026.

## Time-series storage and bucket activity

The [collStats command](https://www.mongodb.com/docs/v8.0/reference/command/collStats/)
and [aggregation stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/collStats/)
read bucket counts, compressed sizes, average bucket bytes and physical
indexes. Snapshot selection verifies the paired view, source, collation
and generation before reading the bucket collection. A concurrent drop
retires the generation's activity. Per-batch changes to the catalog counters
become visible only on commit. The command reports the logical namespace.
The stage reports physical counts, including with count and storage
requested together. Byte totals use the requested scale, while the
average bucket size stays in bytes.

Insertions track open and archived intervals, schema changes, sizes, count
limits, backward timestamps, ordered and unordered commits, and indexed
reopening. A bounded directory keeps bucket identifiers for eligible late
appends. Long runs of a repeated literal now seed zero-delta encoding.
A separate regression checks a run of missing values before a new value.

The reference trace recorded the same 1,972 cases twice. It covers
time-only and metadata collections, explicit physical lookups, backward
and mixed-schema writes, hidden indexes, rollover, reopening, deletion,
recreation and scaling. For `waitForLock: false`, a namespace-only busy
reply can occur. The live test retries only that exact shape. A durable
four-writer test checks the first 160 measurements, aborts a bucket
rewrite and verifies unchanged data and counters. It reaches 168
measurements in five buckets, closes the store and verifies the physical
totals after reopening. A subsequent append reopens one bucket with fresh
process counters.

Binary SHA-256
`278e46cf46a96a261cca6f3bed6a12a029213736eac6f75dae87907049c69ef4`
passed 24,076 comparisons across 26 suites with MongoDB 8.0.38, including
Node time-series operations. The four-worker in-memory replay passed
236,545 cases in 182 traces and 410 groups in 343.48 seconds.

Remaining checks include cache pressure and eviction, mixed rollover
order across batches, storage-engine-specific bytes, concurrent catalog
changes, bucket corruption, server-wide statistics and recovery.

## Collection latency and scan counters

The [aggregation stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/collStats/)
accepts `latencyStats` with optional histograms and `queryExecStats`.
The listener retains command, read and write times for up to 8,192
namespaces. Transaction counts stay at zero in the standalone profile.
The executing aggregate appears in the first latency snapshot. A deferred
statistics stage sees the completed first batch. Update and delete entries
are timed separately. Consecutive bulk inserts into a single namespace
share a timer. Collection scans follow identifier lifetimes and count the
opening of a scan once even if the initial cursor batch is empty.

The 391-case trace checks option validation, operation counts, histogram
event totals, integer widths, tailable cursors, indexed access, bulk groups,
errors, resets, and view and time-series attribution. MongoDB emits two
namespace fields when latency statistics are requested. An expression sees
the first, physical namespace. Client maps see the last, logical namespace.
The tests cover both, including field iteration, raw reply ordering after
reopening, and the Node driver. An old reader and a concurrent replacement
also check that retired scans cannot increment a new collection's counters.

The first live run passed 36,043 comparisons in 36 suites. After adding
per-statement timers and bulk cases, binary SHA-256
`014090b96d522588f7c91072a5982414a86da7d73f2bb2a991ac44e1490c0c27`
passed 37,995 comparisons in 42 suites against MongoDB 8.0.38. The
four-worker replay passed 236,936 cases across 183 traces in 411 groups
in 331.13 seconds. The frozen tree `6156c9fe97f841f6a3c5f0e60d2a39ea320f3765`
passed release Clippy with warnings denied for the three adapter crates.

Further work includes attribution during plan trials and nested queries,
timing breakdowns for multiple lookups sharing a clock, failed commands,
overlapping catalog changes, storage-engine counters, and replicated
transaction activity.

## Publishing aggregation output into time series

The [8.0 output stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/out/)
accepts a time-series specification. The standalone adapter creates
the destination or checks an existing series for compatible time,
metadata and window fields. It copies secondary index definitions,
packs measurements under a private generation and publishes both the
catalog and the bucket directory on commit. It rechecks the destination
after producing the rows. An index addition or concurrent recreation
during output aborts publication. A nonempty [merge](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/)
into a time series fails with the view error, code 166.

The 964 command cases cover creation, replacement, cross-database
output, empty input, deferred execution, ordinary collections, views,
invalid options and catalog inspection. Two MongoDB 8.0.38 recordings
agreed after validation and normalization of generated identifiers.
A durable regression writes a full page of 1,000 rows before a later
invalid measurement aborts output, checks the previous bucket bytes,
indexes and identity across restart, and then reopens a successful
replacement with 1,001 measurements. Both stores passed the catalog
race checks.

One deliberate safety exception is recorded in the reference defects.
On an existing series with the default window, MongoDB 8.0.38 returned
code 72 for an explicit 3,600-second maximum span without a matching
rounding interval, yet replaced the destination. Mako returns that
error before publication and preserves the previous collection.

Binary SHA-256
`1856b68bfb7686a0a3afc81cbf47313108e9ffc83de5959e4d806e4eff21ce81`
passed 28,325 comparisons across 36 live suites and the Node.js
time-series scenario. The four-worker in-memory replay passed
237,900 cases from 184 traces in 412 groups in 349.65 seconds.

High-cardinality metadata, concurrent expiration, private directory
pressure, very large transactions, nondefault collations, cancellation,
crash recovery and replicated publication need further verification.

Tree `a086a202c8202bb0c15b309a5e237c4949d90e56` passed formatting, strict
Clippy and 941 native tests. The same snapshot produced binary SHA-256
`d82f1f26579ec7f7bcee5213aab1185132e45f98279703a3c30bf5a1ffbf0a7b`.
It passed 368,121 comparisons in 311 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.

## Time-series read plans

MongoDB's [time-series indexes](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-index/)
operate on buckets. The paired view expands with the catalog's range
information. The pipeline splits out metadata, pushes necessary
conditions into the physical scan and retains event predicates for
individual rows. Sufficient predicates allow the unpack stage to accept
an entire bucket. A disjunction of bounded clustered scans deduplicates
by record identity before unpacking. Tests compare the [winning plans](https://www.mongodb.com/docs/v8.0/reference/explain-results/),
trial alternatives, actual examination counts and residual stages.

[Extended dates](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-limitations/)
can wrap around the seconds in an ObjectId. The server remembers a
rounded bucket start outside the signed 32-bit seconds interval. The
flag stays set across deletes and restarts. Fresh generations start
with bounds enabled. Older time-series catalogs without the flag use
the conservative scan. Durable tests exercise the epoch, the January
2038 transition, overlapping prefixes, deletion and recreation.

Two MongoDB 8.0.38 recordings of 1,566 cases had SHA-256
`02aeb2ac2190e1ad306ea450a330a020126c4d22368641da45a88c3696ae403a`.
Independent branches of the unpack event filter were ordered by field
for comparison after the reference returned both permutations. The
client command and planner branch ordering remain significant.
The memory and durable runs passed. The final binary SHA-256
`8b4731e29a73df3b8a6c0475aa7d7f0fdc6b751524b5c2ff1ab8a8d46ed146ba`
passed 58,111 live comparisons across 49 suites, including the Node.js
overlap check. The four-worker in-memory replay passed 239,466 cases
from 185 traces in 417 groups in 439.51 seconds.

Further work includes projections with event filters, time-ordered
sorts, native unpack stages, more hints and compound index trials,
collations, count and distinct plans, write explanations, extended
dates on mixed-schema buckets and catalog changes during cursor reads.

The full matrix for the geospatial and bucket statistics snapshot
`e61d7af005b9993d41052687d2df0dc513f2bde0` finished on December 20, 2026.
The pinned release binary with SHA-256
`4391830066e77ed72019d4d9c32482a196c74db980e077538ae5fd1f2b7f5570`
passed 2,292,727 Python comparisons, 107 shared Node.js scripts and 110
Node.js scenarios in 105 minutes and 47 seconds.

## Single-member replica set bootstrap and discovery

The opt-in `--replSet` endpoint starts without a configuration. A valid
single voting member can initialize the set and update its configuration.
A native transaction stores the member in `local.system.replset`. Reopening
a configured store checks the set and address before advancing the term.
The server records committed operation times alongside the writes and
publishes topology changes to waiting clients. Driver discovery includes
uninitialized and writable states, configuration and status reads and
the default read and write concerns.

Run `bash scripts/test_mongodb.sh replica` in the build container for the
disposable MongoDB 8.0.38 and Mako comparison. It passed 75 checks,
including PyMongo and Node.js discovery, a restart and a rejected
configuration. The reference exited on a non-default deprecated
`settings.getLastErrorDefaults` configuration in an isolated probe.
Only Mako runs that regression and must reject the configuration before
persistence. The native tests passed 24 consecutive runs with three test
threads, including competing initializers on both stores and a failed
restart that preserves the term. The same binary with SHA-256
`a9d05eccf3aba640ac5aed5577a4769c8a955afe387c1ce43b6d95d4c9b9af73`
passed 15,579 standalone comparisons across 25 suites.

The single-member endpoint is a first step. Retry history, multi-command
transactions, change streams, replicated elections and failover, member
authentication, more replica configuration options and exhaust monitoring
still need work at this checkpoint. See the MongoDB 8.0 documentation on
[replica set configuration](https://www.mongodb.com/docs/v8.0/reference/replica-configuration/)
and [hello](https://www.mongodb.com/docs/v8.0/reference/command/hello/).

## Single-member retryable writes

The single voter implements the [retryable writes contract](https://www.mongodb.com/docs/v8.0/core/retryable-writes/)
for acknowledged inserts, single updates and deletes, findAndModify and
MongoDB 8.0 bulkWrite. A session checkout serializes attempts even across
independent connections. The high water mark includes newer attempts with
no matching document or with write errors. Each actual mutation, its
statement result, the durable session decision, the config.transactions
row and the operation time share one native transaction. A second
statement can proceed after an earlier one committed or a client lost its
reply. Default and explicit statement numbers are tested, including
partial replay, unordered errors and upsert identifiers.

Native snapshot leases can move between workers. The transaction-local
write set merges inserts, replacements and tombstones into forward and
reverse scans. Each storage operation has its own rollback boundary.
Commit rechecks the affected rows, record incarnations and catalog keys
against current storage. It stamps revisions at publication and delays
index, capped, time-series and plan-cache effects until apply succeeds.
The memory and durable tests include detached snapshots, abort during the
last metadata write, namespace replacement and concurrent updates.

Nine focused native tests passed. The reference and Mako single-member
runs passed 138 comparisons. Both PyMongo and Node.js command listeners
observed numbered requests with driver defaults. Sixteen concurrent
requests for the same increment caused one change and 15 replays.
A client discarded a findAndModify reply, independently modified the row,
and verified the first image and current row before and after a restart.
The binary with SHA-256
`0ba724d22056f00df47fbcb4b20257f8ade87cad0ff8407d1e13e5aae74bf7f6`
passed 22,847 standalone comparisons in 32 live suites. The four-worker
memory replay passed 239,466 cases from 185 traces in 417 groups in
345.59 seconds.

Open work includes history expiration, complete statement-ID and parser
diagnostics, cross-command reuse, oversized results, repeated failed
acknowledgments, crash injection, mixed write concern and authentication
scenarios and failover. The current native command bound is 32 MiB with
indexes and the saved reply included.

Tree `35d056149a1c7071f65bde9c5b35e1854f980c6b` passed formatting, strict
Clippy and 953 native tests. The same snapshot produced binary SHA-256
`76e28184fb41e187035fe9a292644ac5f60f646b5b15a95d04430a803ce5f377`.
It passed 379,597 comparisons in 323 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The same binary passed 138 single-member comparisons.

## Transactions and snapshot reads on one member

A session checkout owns the transaction until a command finishes. Further
commands can use another connection. A retained read snapshot and a sorted
overlay expose staged writes and hide deletions to the same session. Other
readers keep seeing committed data. Commit checks the modified keys and
collection generations, rebases collection revisions and publishes the
writes, index changes, session decision and operation time in one native
transaction. Conflicting writes produce a transient transaction error.
An error, explicit abort, session cancellation or superseding transaction
discards the overlay. Repeated commits of a durable write decision work
after restart. Open transactions do not survive a restart.

Snapshot reads also work outside transactions. A bounded history retains
up to 1,024 recent positions for five minutes by default. A cursor or an
open transaction can keep its own position alive beyond that ring.
Older requests can receive SnapshotTooOld and timestamps ahead of the
member receive InvalidOptions. Transactions including index and session
writes share the native 32 MiB limit. Shared index pages and allocation
keys can still cause conflicts between writes to different records.

PyMongo and Node exercised transaction helpers, retry after a conflict,
snapshot sessions, cursor ownership, metadata validation, and lost commit
replies. Eight native tests passed on the fast path, including overlay
ordering and long snapshots across 1,025 updates. The binary passed 276
single-member comparisons and 24,649 standalone comparisons in 38 suites.
The memory backend replay passed all 239,466 comparisons in 185 traces
and 417 groups on four workers in 350.49 seconds.

The remaining areas include distributed transactions, prepare and recovery,
arbitrary point-in-time history, exact conflict granularity, and more
command-specific validation. See [snapshot read concern](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/),
[transaction operations](https://www.mongodb.com/docs/v8.0/core/transactions-operations/) and the
[commit command](https://www.mongodb.com/docs/v8.0/reference/command/commitTransaction/).

## Transaction limits and server counters

Two [server settings](https://www.mongodb.com/docs/v8.0/reference/parameters/) now work at startup and
at runtime. A new transaction takes its own deadline from
`transactionLifetimeLimitSeconds`. Background maintenance and checkout
discard expired transactions. A change to `minSnapshotHistoryWindowInSeconds`
affects historical lookups while existing cursor leases stay usable.
The limit of 1,024 positions still applies.

Counters move with transaction checkout, inactivity and completion.
Errors, supersession, killSessions and timeout all release an open
transaction. Retry statistics count a replayed batch once and each
replayed statement separately. Consecutive successful inserts to one
namespace contribute a grouped session write. Detailed last-commit
statistics, prepared transactions and interruption of long in-flight
statements still need work.

MongoDB 8.0.38 produced two byte-identical captures of 473 parameter
comparisons. Ten native replica tests, strict Clippy, 335 single-member
comparisons, 27,753 comparisons in 44 standalone suites and the 239,466
comparison memory replay passed. The latter ran in 371 seconds.
The Node find error test now preserves BSON Long on both cursor
open paths so small random identifiers cannot be resent as doubles.

## Single-member write concern and index commit quorum

The member normalizes numeric, named and tagged [write concerns](https://www.mongodb.com/docs/v8.0/reference/write-concern/).
After local application an unavailable acknowledgment returns
`writeConcernError` with the requested concern and provenance.
A client can retry the same statement with another concern. Local
database writes skip replication acknowledgment. Configuration checks
include positive counts and tag keys in named modes.

[createIndexes](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/) checks member count and named
tag modes before installation. It returns the normalized quorum for
new and existing indexes. A request that cannot reach its quorum
leaves the catalog unchanged. Tests include successful and failed
transactional builds, a reconfiguration, restart and a PyMongo
WriteConcernError with the inserted document still visible.

The binary passed 425 replica comparisons, 27,026 standalone comparisons
in 45 suites and strict Clippy. Multi-member votes, lag, elections,
changes during an active build, more detailed error ordering and
unusual tag combinations still need coverage.

## Persistent defaults for read and write concern

The primary handles [setDefaultRWConcern](https://www.mongodb.com/docs/v8.0/reference/command/setDefaultRWConcern/) and
[getDefaultRWConcern](https://www.mongodb.com/docs/v8.0/reference/command/getDefaultRWConcern/). Changes update the private
record and the visible config.settings row together. The previous concern
applies to a settings write unless the client supplies an override.
A write concern failure can therefore return an error after the new
defaults were applied. Explicit read and write concerns, omitted fields
and empty objects have separate tests. Global write concern cannot be
cleared once set. A reader can still restore the implicit read default.

The differential tests check the settings command, the in-memory cache,
the catalog under local read concern and restart. They cover failed
acknowledgments, read-level admission when starting a transaction and
global defaults for commit. The member has a single committed view.
Secondary visibility, multi-node propagation, direct writes to the
settings collection and additional per-command read restrictions remain
open. The same binary passed 491 replica comparisons twice, 30,130
standalone comparisons in 51 suites, ten native replica tests, strict
Clippy and 239,466 memory comparisons in 351.46 seconds.

## Nonblocking collection statistics under contention

The previous release run saw a namespace-only row for a missing collection
when a different database held the catalog gate. Nonblocking aggregation
sources now check the committed catalog snapshot before returning limited
statistics. An absent storage source returns NamespaceNotFound while a
busy existing collection can still return only its namespace. The separate
collStats command keeps its own nonblocking reply. Tests hold the gate
on both storage backends. Both native statistics tests and 3,093 live
comparisons in six suites passed.

The earlier release tree `0abe9281` completed its same-binary rerun on
2026-12-20 at 07:57 UTC. The saved release digest starts with
`a67d2eaf41fc45c7`. All 235 completed groups were reused. The remaining
integration phase and report passed. The run counted 2,294,082 Python
checks and 110 Node scenarios across 107 scripts. The preceding
contention failure is covered separately by the collection statistics
regression on both stores.

Tree `749df52b3c964bbeace2770468f71f6b8f9746f8` passed formatting, strict
Clippy and 959 native tests. The same snapshot produced binary SHA-256
`1e5014d4110eca6ef1d7337da92c8a1aaa66fcfcf35193436f7b6b14f1444ff9`.
It passed 383,801 comparisons in 331 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The same binary passed 491 single-member comparisons.

## Durable single-member operation log

A configured member stores the [replica set oplog](https://www.mongodb.com/docs/v8.0/core/replica-set-oplog/)
as an identifier-free capped collection. Timestamps in the storage keys
order the records. DDL, committed writes, the retry statement marker and
the log entry share one storage decision. Buffered transaction operations
become an ordered `applyOps` record at commit. Aborts never reach the log.
An election marker separates restarts. The
[appendOplogNote command](https://www.mongodb.com/docs/v8.0/reference/command/appendOplogNote/)
accepts a conditional upper bound on cluster time. The
[transaction counters](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/)
include the operation count, logical size and effective concern of the
last nonempty commit.

`tests/mongodb/replica_oplog.py` checks the public collection through
PyMongo. It covers normal and tailable reads, duplicate retries, transaction
visibility, notes, DDL, updates and durable reopen. A Rust regression on
both stores applies generated deltas to the previous row and compares
the encoded result byte for byte with the new row. A second test protects
the physical log, transaction table, replica configuration and concern
defaults against indirect writes. The modifier trace distinguishes whole
object assignments, dotted writes, appended elements, filtered changes
and sparse array padding.

The local log starts at 256 MiB. Exact internal and time-series entries,
more update encodings, splitting large transactions, DDL ordering for
concurrent builds, rollover and sizing controls, secondary replication,
rollback and initial synchronization remain open. The standalone profile
does not generate log records.

The isolated binary `027e860d` passed 598 replica comparisons with
MongoDB 8.0.38 and 35,194 live checks in 63 focused suites. Twelve native
replica tests and strict Clippy passed. Four in-process workers replayed
239,466 cases across 185 traces in 6 minutes 38 seconds.

Release tree `e8050469` finished on 2026-12-20 at 08:25 UTC with
2,295,648 Python checks and 110 Node scenarios across 107 scripts. The
saved binary digest starts with `1a7487173a4de98e`.

## Single-member change streams and driver recovery

A `$changeStream` cursor seeks the local log by timestamp. The cursor
preserves the operation index within a transaction, including filtered
operations. Typed tokens identify the collection and operation. High-water
marks advance on empty batches. A new committed snapshot is obtained for
each page and released before an idle wait. A pinned cursor observes
kill requests and wakes on writes. Collection, database and cluster
scopes require both find and changeStream privileges.

Ordinary events include document keys, timestamps, wall times and
version 2 update descriptions. The cursor can look up the latest row
by collection UUID. Expanded DDL covers creation, index builds and drops,
collMod, rename and drop. The stream invalidates on the relevant rename
or drop. The driver can start after that notification. Transforms must
preserve the resume token. Unsupported blocking stages fail during
construction.

The PyMongo 4.18.0 and Node 7.7.0 replica suite passed 782 comparisons
against MongoDB 8.0.38. The checks include token bytes for numeric,
object, string, date and binary identifiers, repeated transaction
resumption, nested array paths, projected streams, invalidated names
and reconnecting after durable reopen. Both native backends passed
cursor cancellation during a wait and committed write notification.
Fourteen native replica tests and strict Clippy passed.

Additional KeyString types, pre-images, splitting large events, more
catalog and system events, retention, explain, secondary reads and
failover still need coverage. See the [change stream stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/changeStream/),
[event formats](https://www.mongodb.com/docs/v8.0/reference/change-events/) and
[driver specification](https://specifications.readthedocs.io/en/latest/change-streams/change-streams/).

## Change stream pre-images and post-images

`create` and `collMod` can enable `changeStreamPreAndPostImages`. A member
keeps the previous row at its collection UUID, commit time and operation
index in `config.system.preimages`. The image and its oplog entry commit
together. An aborted transaction leaves no image. Setting `fullDocument`
to `required` or `whenAvailable` reconstructs the committed post-image
from that row and the recorded delta. A later update or delete does not
change this result. `updateLookup` separately fetches the current row.
Eviction removes images alongside their log entries. Timed cleanup reads
[changeStreamOptions](https://www.mongodb.com/docs/v8.0/reference/cluster-parameters/changeStreamOptions/)
between bounded batches during the TTL pass. The member reports the
saved cluster parameter timestamp.

Fifteen native replica tests, strict Clippy and 843 comparisons on the
two drivers passed. The TTL regression on both storage backends expires
35 images and verifies the entire log remains unchanged. The driver test
reads a transaction containing two changes to the same row, an operation
on a second row and a delete. It verifies the images, positions,
abort behavior, resumption and the image collection. A further 23,855
comparisons passed across 33 focused suites. Exact background scheduling,
very large transactions, concurrent metadata transitions and multiple
members remain open.

## Oversized change events

A final [split stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/changeStreamSplitLargeEvent/)
packs complete top-level fields in size order. Each fragment carries
its own identity and fragment count. Resumption skips fragments already
delivered. If one field does not fit, the stream returns an error. The
comparison includes an event projected into three fragments, resume
at each fragment, and a one-byte transition between one and two parts.

The image build replayed 239,466 comparisons in 185 traces in 6 minutes
1 second. The subsequent split build `568fc4d8` passed 859 single-member
comparisons on both drivers and strict Clippy. Additional work includes
changed pipelines on resume, unusual identifier types, large transaction
entries, memory pressure, secondary reads and failover.

Tree `23ccabda8d5dfcd36864645a73d7398f2078304c` passed formatting, strict
Clippy and 964 native tests. The same snapshot produced binary SHA-256
`1a9dbf62366e96f203ef051ac1586002365c05a7ec867634be5fe7bf19e1af2b`.
It passed 393,523 comparisons in 350 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The same binary passed 859 single-member comparisons.

## Oplog capacity and retention

A member takes its first log size from `--oplogSize` or five percent of
available storage within the 990 MiB and 50 GiB default bounds. The
[resize command](https://www.mongodb.com/docs/v8.0/reference/command/replSetResizeOplog/)
accepts fractional megabytes, enforces its 990 MiB minimum and persists
the new capacity in the catalog. A [minimum retention period](https://www.mongodb.com/docs/v8.0/core/replica-set-oplog/)
can be set at startup or changed on a running member. A restart reapplies
the configured period. The change takes effect at commit. A log can
exceed the size threshold while the oldest row is still protected.

The storage path removes an expired prefix and its matching change
images on append. A durable starting position distinguishes missing
history from an untruncated log even when a user appends a message
identical to the initiation note. A resume before retained history
returns error 286 with the non-resumable label. The driver and native
tests cover metadata, failed changes, restart and rollover. Truncation
scheduling and physical space reclamation differ from WiredTiger.
Older stores without an origin marker conservatively reject requests
that predate their earliest surviving record.

Build `9023e6b4` passed 911 replica comparisons, 56,169 live comparisons
in 91 focused suites, 17 native replica tests and strict Clippy. The
in-memory suite replayed 239,466 checks in 185 traces in 6 minutes
20 seconds. Multiple replicas, slow consumers under load and recovery
around simultaneous checkpoint and retention changes still need tests.

The earlier retryable-write release completed its same-binary rerun
on 2026-12-20 at 08:48 UTC with digest prefix `1509bde120f9f3a8`.
After the Node driver test correction the run covered 2,295,648
Python comparisons and 110 Node scenarios across 107 scripts.

## Stepping down and electing a single voter

A member processes [stepdown](https://www.mongodb.com/docs/v8.0/reference/command/replSetStepDown/),
[freeze](https://www.mongodb.com/docs/v8.0/reference/command/replSetFreeze/)
and maintenance requests. Without a caught-up peer, normal stepdown waits
for the catch-up deadline. Forced stepdown closes write admission at the
document commit gate, interrupts active participants and makes the member
eligible for secondary reads. Maintenance enters recovering state until
the final maintenance request is cleared. On election the node records
the term, clock and primary transition together before accepting writes.

Commands retain the term observed on entry. A race test blocks an old
writer through a complete stepdown and re-election, then verifies that
neither its document nor an oplog entry can commit in the new term.
Read preference, transaction errors and retry labels have live driver
coverage. Build `a764a57c` passed 18 replica tests, strict Clippy and
982 single-member comparisons. Peer voting, catch-up, forced transition
timing under load, rollback and network partition tests remain open.

The earlier transaction release with digest prefix `246521748132282f`
finished the full run at 09:12 UTC on 2026-12-20. It passed 2,295,648
Python comparisons and 110 Node scenarios across 107 scripts.

## Streaming driver monitoring and cursor batches

The [OP_MSG protocol](https://specifications.readthedocs.io/en/latest/message/OP_MSG/)
allows one request to initiate a sequence of responses. Each response
links to the previous message ID, includes the requested checksum and
keeps the request compressor. A getMore continuation obtains a new
operation and cursor pin after the previous batch has been sent.
The server stops on an error or cursor exhaustion. Socket disconnects
release a tailable cursor during its awaitData wait. A secondary closes
a connection after rejecting a write that prohibits a response.

[Streaming monitors](https://specifications.readthedocs.io/en/latest/server-discovery-and-monitoring/server-monitoring/)
use a process ID and topology counter. An unchanged version waits for a
deadline or topology change. Tests follow stepdown through re-election,
including servers that combine intermediate wakeups. Connection metrics
track active streams after the first reply and count waiting monitors.

Build `1f0423fd` passed 18 native replica tests, 35,243 live checks in
65 suites and 1,908 further compression and idle connection checks.
After extracting the handshake response path, build `fa2fb838` passed
strict Clippy, 1,469 focused checks and 1,007 member comparisons.
PyMongo exhaust cursors and raw frames exercise zlib, Snappy, Zstandard,
CRC-32C, cancellation and connection reuse. More slow-reader, TLS,
change stream and concurrent session cases remain open.
The in-memory run replayed 239,466 checks in 185 traces in 6 minutes
39 seconds with four workers.

Tree `cc29258d9622683e1f2faa6a5c532c29669154f6` passed formatting, strict
Clippy and 967 native tests. The same snapshot produced binary SHA-256
`467e8fe9497f8475fb42582c34299ad7ebd5c5d753d8a113fe232ad1671a374e`.
It passed 393,572 comparisons in 352 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The same binary passed 1,007 single-member comparisons.

## Fixed Mako Raft replica groups

A document server can join a fixed group of two to seven equal-priority
data-bearing voters. Each process runs its own Raft host and STO database.
The elected host must confirm a fresh quorum and commit its application
election before admitting primary writes. The application thread applies
the same certified physical changes on every voter. This includes
documents, index entries, catalog rows, session decisions, pre-images
and the operation log. A write waits for majority commitment even with
`w: 1`. Higher numeric concerns check the peers' applied positions. An
unresolved durable submission fences the database until it is reopened.

### Running the development group

Use trusted processes on one machine. The Raft transport is plaintext
SRPC and both lists are restricted to IPv4 loopback. Pick unused ports,
three separate empty directories and one random group number for all voters.
Start all three processes concurrently. An example for member zero is

```sh
group=$(python3 -c 'import secrets; print(secrets.randbelow(2**63-1) + 1)')
peers=127.0.0.1:27101@127.0.0.1:28101,127.0.0.1:27102@127.0.0.1:28102,127.0.0.1:27103@127.0.0.1:28103
mako-mongodb --bind 127.0.0.1:27101 --dbpath /tmp/mako-demo-0 \
  --replSet demo --makoRaftPeers "$peers" --makoRaftBootstrap "$group"
```

Use client ports 27102 and 27103 and directories ending in 1 and 2
for the other voters. Keep the group number, set name and ordered
endpoint list identical. When the listeners are ready, use direct
connections and send `{replSetInitiate: 1}` on the admin database.
Try the next member on code 10107 while locating the elected leader.
Applications can then connect with the three client addresses and
`replicaSet=demo`. Restart each process with its original configuration
and directory, omitting `--makoRaftBootstrap`. The `MAKO_REPLICA`
manifest rejects a changed identity or accidental standalone open.

### Verification and limits

The container test `bash scripts/test_mongodb.sh replica-group`
runs the same scenario against three MongoDB 8.0.38 processes and
three Mako processes. It uses PyMongo and the Node driver to verify
discovery, secondary reads, crash failover, pinned retries, transaction
decisions, stream resumption, rejoin, timeouts and loss of quorum.
Build `8f54e648` passed 49 group and 1,007 single-member comparisons,
the focused storage and replica tests, and strict Clippy.

Membership changes, peer authentication, cross-host deployment,
delayed members, mixed MongoDB and Mako voters, member-local storage,
rollback and complete election and health diagnostics remain open.
All voters currently share the same physical oplog limits.

The earlier collection statistics release with digest prefix `cb11e867b92fd149`
completed at 09:48 UTC on 2026-12-20. It passed 2,295,764 Python
comparisons and 110 Node scenarios across 107 scripts.

## Replicating large document changes

A legal 16 MiB document can require more than one Raft entry once the
operation log and indexes are included. STO now accepts a bounded series
of ordered frames for one certified transaction. The durable staging
area survives recovery and checkpoint transfer. Only a verified final
frame can publish the rows and request outcome. A term change or
unrelated decision invalidates an incomplete prefix.

The ordinary command limit stays at 32 MiB. The assembled change set is
limited to 128 MiB including internal rows. Larger transactions, indexes
with extensive fanout and exact error precedence need more coverage.
Build `4a8e8b91` passed the 16 MiB failover case and rejection above
the BSON limit, 51 group and 1,007 single-voter comparisons, 36,669 live
comparisons across 68 suites, strict Clippy, 30 STO tests and the
three-voter storage test. The Raft host passed 23 tests.

## Controlled handoff between voters

The Raft host can yield a term, defer local campaigns and start an
election on demand. Deferred voters can still vote for their peers.
The MongoDB command layer checks eligible peers and catch-up before
handoff, fences the old primary and retains freeze and nested
maintenance state during topology refresh. A step-up needs an actual
election and a fresh quorum. Stepdown and freeze deadlines, process
crashes during transition, priority changes and delayed secondaries
need additional coverage.

Build `19a3cc1a` passed strict Clippy, 66 three-voter and 1,007
single-voter comparisons. The native election test checks that a
deferred voter stays out of the race until it is eligible again.

## Selecting tagged voters and acknowledging writes

Tag validation considers the whole configuration, including keys
absent on the primary. Numeric, named and ad hoc write concerns count
distinct values on voters that reached the request's applied position.
The three-member test uses PyMongo to target each secondary by rack.
It checks a mode satisfiable only by a secondary, impossible tag
patterns and timeouts after losing a voter.

Build `dc4bcf04` passed 77 group and 1,007 single-member comparisons,
19 focused native tests and strict Clippy. The Raft host passed 24
tests and the in-memory run replayed 239,466 checks in 185 traces in
6 minutes 34 seconds. Delayed replicas and concurrent changes to tag
membership remain open.

## Causal and linearizable replica reads

A causal read waits for the required locally applied position. An
explicit operation term takes precedence over the timestamp, except
for the unspecified term of -1. Transaction admission waits before
checking out the session and selecting its initial view. Waiters
observe maxTimeMS, cancellation, shutdown and client disconnects.
Linearizable reads require a primary and a new Raft quorum round
after the request starts.

The 101 group comparisons include deadlines, old and future terms,
PyMongo causal reads and the secondary rejection of linearizable
reads. The in-memory test exercises a blocked transaction alongside
a concurrent writer. Build `2ab8ba16` also passed 1,007 single-member
comparisons, 20 replica tests and strict Clippy. Exact timeout
diagnostics and read concern validation for other commands remain open.

## Historical reads on every voter

A follower used to miss writes applied between topology polls. The
first historical read in a 12-write sequence returned SnapshotTooOld.
The application thread now retains the view and timestamp together
for each completed change. Partial frames cannot publish a view.
A checkpoint installation discards the old generation. The retained
index holds up to 1,024 recent views per voter for five minutes by
default. Pinned cursors keep their selected view independently.

Build `91282b96` passed 134 group and 1,007 single-member comparisons,
30 STO tests, the storage failover test, 20 replica tests and strict
Clippy. The live test compares five timestamps on each voter before
and after handoff, including historical cursor continuation. The
native concurrency test verifies that the marker, applied position
and retrieved rows agree during multirow writes. Older history across
restart and recovery under memory pressure remain open.

## Logical time and idle primaries

An unauthenticated replica accepts valid cluster timestamps subject to
the configured logical clock drift limit. The default is 31,536,000
seconds. This can advance the timestamp assigned to the next write.
Causal reads still wait for the applied operation time. An authenticated
replica ignores unsigned metadata for clock advancement until signing
keys and signature verification are supported.

The primary can write a periodic no-op after an idle interval, ten
seconds by default. Startup settings include `periodicNoopIntervalSecs`,
`maxAcceptableLogicalClockDriftSecs` and `writePeriodicNoops`. The last
setting also changes at runtime. A restart test disables idle writes,
checks the clock bounds and enables the writer on a quiet server.
Build `b251eddb` passed 1,020 single-voter, 134 group and 17,172 live
comparisons across 22 focused suites. The replica and timestamp tests
passed with strict Clippy. Exact timing under partitions, signed gossip
and the wider server parameter inventory remain open.
The replay ran 239,466 comparisons across 185 traces in 6 minutes
2 seconds.

Tree `b0dbb39e2da8dd2e9e7c9e331dd95780337f0053` passed formatting, strict
Clippy and 998 native tests. The same snapshot produced binary SHA-256
`35204e992be40a4a23acef5e7c25c2db4e1e6ca9d6db77e73227467048012915`.
It passed 395,036 comparisons in 355 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The binary also passed 1,020 single-member and 134 three-member comparisons.

## Automatic Raft checkpoints and voter recovery

A voter checkpoints its applied state after 8,192 entries or 64 MiB
of applied payload. Counts survive restart. Checkpoint creation holds
the application at the selected index while the host can still confirm
read authority. Installing a replacement generation invalidates old
history and resumes application at the first entry after the cut.

Build `ca98eeac` passed 136 three-voter and 1,020 single-member checks.
The group wrote a second full-sized document with the former leader
offline, compacted the surviving logs and wrote an additional row.
The returning voter installed the checkpoint, read both large documents
and applied the later change. The native test also reopens every data
directory. The 25 Raft host tests, storage failover test, 21 focused
replica tests and strict Clippy passed. Recovery of a new member and
rollback of divergent histories are separate open items.

The earlier oplog release with digest prefix `739581c0b28f15d6`
finished at 10:17 UTC on 2026-12-20. It passed 2,295,764 Python
comparisons and 110 Node scenarios across 107 scripts.

## Private collections on each replica member

Each voter keeps ordinary collections in the local database under
`member-local` in its own dbpath. Raft checkpoints contain the shared
configuration and oplog. Reopening a voter requires the private store
manifest. Earlier development directories without this layout require
a separate migration. Keep both stores and the Raft data together.

On a secondary, a private write can proceed without a primary write
token. Listing collections and reporting database sizes consult both
catalogs. dbHash excludes the local database. A local snapshot reports
the selected cluster time and can see private writes made after that
time. Mixed bulk writes route each operation to the owning store.
A primary can publish a local aggregation to a replicated destination
through `$out` or `$merge`. Cross-database renames reject a change
between local and replicated namespaces. Cross-store joins, secondary
output routing and special system namespaces still need more tests.

Build `fe1f6c59` passed 205 group and 1,020 single-member comparisons,
43,290 comparisons in 85 live suites, and a 239,466-case replay of 185
traces in 6 minutes 28 seconds. The native checkpoint and restart test
passed five consecutive times. The group reads private rows and indexes
on each voter after a forced restart and projects oplog entries that
wrap a full 16 MiB document. The increased internal size allowance also
covers pre-images and leaves ordinary document validation in place.

A disposable MongoDB 8.0.38 voter aborted during a local index build
before its feature compatibility version was initialized. The live
comparison waits for every voter to report version 8.0 and complete
initial sync. The earlier startup case runs against Mako alone.

The earlier streaming release with digest prefix `6e066be93c7efa13`
finished at 10:40 UTC on 2026-12-20. It passed 2,295,764 Python
comparisons and 110 Node scenarios across 107 scripts.

## Runtime TTL monitoring on replica members

The TTL monitor has six startup and runtime controls for its enabled
state, sleep interval, batching, deletion targets by time and document
count, and sub-pass duration. Each primary expires replicated rows and
logs the deletes. Every voter also expires its own private rows, even
when the primary monitor is disabled. Storage commits stay bounded and
recheck catalog and index identity. Busy indexes keep their scan position
when the monitor yields to another index. The deferred queue holds up
to 1,024 targets. The server reports deleted documents, passes and
sub-passes through serverStatus. Per-collection scheduling priorities,
counter timing, elections during a pass and sharded TTL require more work.

Build `75461992` passed 214 group checks, 1,020 single-member checks,
6,456 comparisons across 11 live suites and ten focused storage tests
with strict Clippy. In this run, the real expiry check took 3.62 seconds
and the two-cycle hashed TTL check took 2.19 seconds. Earlier runs
using the default interval took 60.77 and 92.43 seconds respectively.
Both tests now restore the prior parameters when they exit. The raw
parameter comparison still checks the defaults and error boundaries.

## Backup locks on three voters

The first fsync lock waits for in-flight Raft application and holds a
lease through the last nested unlock. The locked node can still receive
and persist log entries. It defers application, checkpoint installation,
elections and publication of new data. Acknowledgments use applied
positions. A primary write that exhausts its time limit under the lock
returns code 50. Waiting for a locked secondary can produce a write
concern timeout with code 64. A reader retains the same store through
transaction certification during a checkpoint swap.

Build `4fa805e5` passed 242 group checks, 1,020 single-member checks,
11,058 comparisons in 27 live suites, 26 Raft host tests, 21 focused
replica tests, strict Clippy and five consecutive restart tests. Four
PyMongo clients completed 33 reads during recovery after four 16 MiB
writes with a voter offline. Restoring a full physical backup, cleanup
after long-lived snapshots and more failure injection remain open.

## Authentication across replica failover

The three-voter test now bootstraps a user through the localhost
exception, then authenticates clients using SCRAM-SHA-256. PyMongo and
Node.js read replicated rows after credentials propagate. The test
checks denied writes, grant and revoke on active connections, failover
and rejoin. It passes generated credentials to Node over standard input.
Run `bash scripts/test_mongodb.sh replica-group --auth-only` to isolate
this part of the group check.

All 37 authentication checks passed on `4fa805e5`. The combined driver
run completed 279 comparisons in 2 minutes 56 seconds, including three
Node.js cycles. Mako's internal Raft transport still requires trusted
loopback peers. Client authentication does not secure replication traffic.

Tree `10741e62d158702a3a71fdfac0788dcddb5da8fc` passed formatting, strict
Clippy and 1001 native tests. The same snapshot produced binary SHA-256
`4acb4a7355d41fff7f9fb8e907d93388384fc31e55fc037b4b11e2cb095dca55`.
It passed 396,024 comparisons in 357 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The binary also passed 1,020 single-member and 279 three-member comparisons.

## Embedded config server and first data shard

Start with a fresh dbpath, for example

```sh
mako-mongodb --dbpath cfg --replSet cfg --bind 127.0.0.1:27017 --makoRouter 127.0.0.1:27018
```

Run `replSetInitiate` on port 27017 and
`transitionFromDedicatedConfigServer` on the router at port 27018.
The direct listener reports a config server replica member. The
loopback router reports `isdbgrid` and drivers discover a sharded
topology. Its connection budget, cancellation, sessions, TLS and client
authentication share the server process. Each endpoint owns its cursors.
The first version uses one voter. The role and set name are durable.
A regular data directory with existing collections cannot be adopted
automatically.

Transactions in the document store maintain the cluster identity, shard
membership, database assignments, versions, case checks and balancer
settings. A dedicated config server accepts empty reads and rejects
application creation until it becomes the data shard. Router commands
read the catalog in process. Flushing checks the live identity. Balancer
rounds check the placement target. Moving a primary or draining the last
shard produces the single-shard failure. Cross-process routing,
additional shards, chunk movement, resharding, external cache
invalidation and distributed commit remain open. The two parameter
help strings describe the implemented options on Mako.

Build `28e065f4` passed 197 comparisons against a disposable 8.0.38
config server and mongos. The two driver cycles check topology,
numbered writes, transactions, cursor ownership and restart. Run
`bash scripts/test_mongodb.sh router` in the MongoDB container. Four
focused native tests cover the memory backend, rollback, role
protection and reopening STO. The binary passed strict Clippy, 43,597
comparisons across 85 focused live suites, 1,020 single-voter checks
and 279 group checks. The [config server documentation](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-config-servers/)
describes the deployment roles.

The stepdown release with digest prefix `81c1a9a8a4bb5a93` passed
2,295,764 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 11:03 UTC on 2026-12-20.

## Sharding a collection on the config shard

The router registers a physical collection, qualifying index, placement
entry and initial chunk in one Mako transaction. It validates compound
prefixes, unique keys, hashed components, the collection collation and
existing indexes. Time-series requests use the bucket namespace and
convert logical keys to `meta` and `control.min` paths. Direct reads of
`config.collections` and `config.chunks` show the same UUID, epoch and
bounds used for routing. Drop and rename update the catalog in the same
transaction. The router handles sharded index and statistics envelopes
and uses the routing key for range size queries in one snapshot.

Writes check shard key components even with validation bypass. The
checks cover inserts, updates, replacement and transaction paths. A
numbered single-document write can change a scalar key on this shard.
Unnumbered, multi-update and array cases include distinct error codes.
Supporting index removal and modification are checked against the
current key. See [shardCollection](https://www.mongodb.com/docs/v8.0/reference/command/shardCollection/)
and [shard key indexes](https://www.mongodb.com/docs/v8.0/core/sharding-shard-key-indexes/).

The build with digest prefix `5dcbae08` passed seven focused native
tests, strict Clippy, 403 router comparisons, 1,020 single-voter checks,
279 group checks and 73,878 comparisons in 105 focused live suites.
The single-shard profile still needs broader DDL concurrency, retry
and index selection coverage. There is no transfer to a second store.

The streaming OP_MSG release with digest prefix `0f24af298e23de7e` passed
2,295,810 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 11:39 UTC on 2026-12-20.

## Chunk edits and shard key refinement

The embedded router supports [split](https://www.mongodb.com/docs/v8.0/reference/command/split/)
by explicit middle, query or exact bounds. It counts entries through a
supporting index, then seeks the median in a second scan. When the
lowest key repeats through the median, it advances to the next distinct
key. The router also accepts [mergeChunks](https://www.mongodb.com/docs/v8.0/reference/command/mergeChunks/),
`mergeAllChunksOnShard` and `clearJumboFlag`. The merge eligibility
test temporarily reduces both history windows in a disposable cluster
and restores them even on failure.

[Refinement](https://www.mongodb.com/docs/v8.0/reference/command/refineCollectionShardKey/)
keeps the collection UUID and ownership history while extending bounds,
updating the epoch and preserving a global maximum. Failed eligibility
checks can still advance a chunk version on the reference server. The
driver suite checks this behavior as well as a complete transaction
rollback after injected errors. Mako consults the committed catalog
immediately. MongoDB can return earlier bounds from the router cache
until refresh, so comparisons explicitly run `flushRouterConfig`.

The build with digest prefix `395ceaf1` passed nine focused native tests,
strict Clippy and 588 router comparisons over two driver cycles. External
routing caches, multi-owner placement, jumbo production and concurrent
migrations remain open.

The tagged-voter release with digest prefix `41e17c000252c0da` passed
2,295,810 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 12:09 UTC on 2026-12-20.

## One-millisecond metadata reads under load

A release run observed MongoDB 8.0.38 timing out on a one-millisecond
`buildInfo` call while Mako completed it. The live comparison now checks
each endpoint against the exact bytes of either its ordinary success
for the same command and database or the complete code 50 timeout. It
keeps the original observations. Only the integer value 1 on these
metadata requests to `admin` and `test` qualifies. Other deadlines, types
and databases retain the previous comparison. The focused suite passed
1,611 live checks. A negative test with an altered timeout code failed
as required.

The logical-time release with digest prefix `ace85b3a6a7e84fe` passed
2,295,848 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 12:35 UTC on 2026-12-20. After the one-millisecond
reference timeout, the rerun reused 235 completed groups and repeated
the sequential phase against the original binary and assertions.

Tree `1df302df87c2b421c093d158bb7837fbb2f1030c` passed formatting, strict
Clippy and 1010 native tests. The same snapshot produced binary SHA-256
`cd39e76b3804de0be20a9e885c2feac21afeb0473aae9d6a81123f9347e5ad91`.
It passed 406,965 comparisons in 366 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The binary also passed 1,020 single-member, 279 three-member and 588
config-shard router comparisons.

## Config shard zones and balancing

The router can [assign a zone](https://www.mongodb.com/docs/v8.0/reference/command/addShardToZone/),
remove it, [change key ranges](https://www.mongodb.com/docs/v8.0/reference/command/updateZoneKeyRange/),
[set balancing options](https://www.mongodb.com/docs/v8.0/reference/command/configureCollectionBalancing/),
control migration permissions and report [collection status](https://www.mongodb.com/docs/v8.0/reference/command/balancerCollectionStatus/).
The config primary reads a consistent snapshot, computes affected
chunks and rechecks ownership and versions when applying each change.
The worker respects nested backup locks. Adjacent zones share a split
point. Each resulting chunk receives its own version. Automatic merging
observes both history windows. Requested defragmentation combines local
chunks within one zone, even above the configured size threshold.

The build with digest prefix `95201803` passed 13 focused native tests,
strict Clippy and 833 comparisons across two driver cycles. The probes
covered disabled and active balancing, duplicate boundaries, age limits,
cancellation between rounds and restart. The one-owner model still needs
cross-shard movement, precise progress reporting, scheduling windows,
concurrent changes and cancellation within a round.

The durable oplog release with digest prefix `e57e3ca9c4c9f150` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 12:55 UTC on 2026-12-20.

## Placement requests on one shard

[moveChunk](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
resolves a query or exact bounds, validates the destination and reports
elapsed time when the recipient already owns the chunk.
[moveRange](https://www.mongodb.com/docs/v8.0/reference/command/moveRange/)
checks bounds and write concern. The local owner keeps its data.
[moveCollection](https://www.mongodb.com/docs/v8.0/reference/command/moveCollection/)
requires another shard. Removing the config shard directs callers to
the dedicated config server transition. Transfer to a different owner,
recipient recovery, orphan cleanup, zone reassignment and draining are
still pending.

The build with digest prefix `d4a4cfac` passed 13 focused native tests,
strict Clippy and 995 router comparisons. A separate set of 637 probes
covered validation, aliases, malformed bounds and destination forms.

The three-voter replication release with digest prefix `093b440fa83af64b` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 13:31 UTC on 2026-12-20.

## Router privileges

The [privilege actions](https://www.mongodb.com/docs/v8.0/reference/privilege-actions/)
for managing a zone allow a cluster grant or the corresponding grants on
catalog collections. Removing a zone from a shard requires reading tags
when using the catalog grants. Updating a range requires reading shards,
reading tags and updating and removing tags. Checking collection status
requires enableSharding on the target. Configuring balancing requires
splitChunk. Ordinary catalog access cannot bypass storage protections.

The router suite starts a disposable authenticated mongod and mongos
with a private keyfile, then checks the same accounts against Mako on
loopback. The build with digest prefix `5231c549` passed strict Clippy,
12 native authorization tests and 1,645 router comparisons including
650 authorization checks. Changes to grants while requests are running
and remote shard authentication need further validation.

The embedded router release with digest prefix `826f581f2460b979` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 14:01 UTC on 2026-12-20.

## Durable unsharding and coordinator controls

[unshardCollection](https://www.mongodb.com/docs/v8.0/reference/command/unshardCollection/)
on the config shard persists the request and donor metadata in a single
Mako transaction. The primary's worker can resume it on restart. The
owner stays local, so it can keep the physical records and index trees.
Completion replaces the UUID, catalog generation, epoch and chunks
atomically and invalidates old cursor identities and plans. Identical
retries share a completion result. A client timeout leaves the worker
running. A new request for the same namespace gets its own result.

The router handles cancellation, [expedited commit](https://www.mongodb.com/docs/v8.0/reference/command/commitReshardCollection/)
and cleanup. The operation type must match for cancellation. The member
accepts the two resharding timing parameters at startup and runtime.
The defaults are 300,000 ms minimum duration and 30,000 ms before the
first remaining-time query. The tests temporarily reduce both and
restore them afterward. Remote transfer, retries after a term change,
phase-specific races, exact intermediate catalog contents, error text
with generated identifiers and final version increments after an abort
remain open.

The build with digest prefix `4688d81d` passed strict Clippy, 17 focused
native tests and 2,014 comparisons including 864 authorization checks.
Tests inject rollback after staging a new UUID, reopen the store, run
the worker twice, check writes after timeout, and compare overlapping
DDL requests. The embedded router consumes version fields while keeping
the remaining raw BSON elements in order. Separate probes covered 209
metadata cases across reads, writes and administrative commands.

Tree `664f59110482c82075aa3671d2b3d9c99bcd9669` passed formatting, strict
Clippy and 1019 native tests. The same snapshot produced binary SHA-256
`4aa15218df9d7a5404ff4a914b421e44db81f685173442da391789862e3e6844`.
It passed 407,081 comparisons in 366 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 31 TLS comparisons.
The binary also passed 1,020 single-member, 279 three-member and 2,014
config-shard router comparisons. The initial router run stopped at
idle merge eligibility on the reference. A repeat of that phase using
the same binary passed. A second run using the same binary and an
explicit primary clock advance also passed.

## Replace a shard key on the embedded owner

[reshardCollection](https://www.mongodb.com/docs/v8.0/reference/command/reshardCollection/)
uses the durable coordinator for the new key, optional zones and
recipient ranges. It validates existing index eligibility, persists
sampled boundaries across restart and builds a compatible index when
the request permits one. The final handoff rechecks documents written
during the operation. The coordinator supports
[commitReshardCollection](https://www.mongodb.com/docs/v8.0/reference/command/commitReshardCollection/)
and [abortReshardCollection](https://www.mongodb.com/docs/v8.0/reference/command/abortReshardCollection/).
Time-series requests use the physical bucket key.

The 8.0.38 reference returned code 9 for a reversed list of otherwise
valid ranges but kept the operation active. Another collection was
then blocked and cleanup timed out. Mako returns the parse error before
recording work. The fixture checks that a subsequent valid request can
start. The chunk merge test advances the primary clock with
`appendOplogNote` after the retention interval so that idle runs test
eligibility against an advancing logical timestamp.

The build with digest prefix `a88a0718` passed strict Clippy, 19 focused
native tests and 2,159 router comparisons, including 891 authorization
checks. The reservoir uses a bounded sample and does not spill. Exact
sample selection, large coordinator records, the write pause while
building an index and moving ranges to a separate recipient remain open.
The tests check legal randomized boundaries and invariants separately
from deterministic errors.

The sharding release with digest prefix `48c710bdfc7e97e9` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 14:28 UTC on 2026-12-20.

## Check routing catalog consistency

[checkMetadataConsistency](https://www.mongodb.com/docs/v8.0/reference/command/checkMetadataConsistency/)
reads the catalog, chunks, zone ranges and local metadata in a single
snapshot. It supports cluster, database and namespace scopes. A cursor
owns the initial results even if later DDL changes the problem. Tests
inject gaps, overlaps, missing indexes, UUID mismatches and missing
local collections. The `checkIndexes` option is parsed and authorized.
Cross-owner comparison needs additional shards.

The build with digest prefix `b255ed50` passed strict Clippy, 22 focused
native tests and 2,560 router comparisons including 1,200 authorization
checks. These cover empty initial batches, getMore, cursor cancellation,
hashed keys, user privileges and restart. Routed aggregate and getMore
replies put the cursor identifier and namespace before the batch. Tests
of [listCollections](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/)
check field order inside every reply, drain every batch and compare the
full set of names and types. The collection order is unspecified.

The diagnostics release with digest prefix `4f0c1fca2730ce16` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 14:46 UTC on 2026-12-20.

## Shard registration and router status

[addShard](https://www.mongodb.com/docs/v8.0/reference/command/addShard/)
recognizes retries for a registered config shard, including duplicate
seeds and the lowercase alias. It validates host and port syntax without
dialing a client-supplied address. The dedicated config server remains
outside the shard list until its explicit transition. `netstat` reports
the configured set and address. Independent shard admission, migration,
Unix socket targets and malformed nested URLs need further work.

The build with digest prefix `3610dcf0` passed strict Clippy, 23 focused
native tests and 2,873 router comparisons including 1,376 authorization
checks. The tests check role boundaries, stable API flags, help and
concern precedence, retries after restart and an unchanged catalog on
failure. The pinned Community binaries returned code 59 for
[getAuditConfig](https://www.mongodb.com/docs/v8.0/reference/command/getAuditConfig/),
[setAuditConfig](https://www.mongodb.com/docs/v8.0/reference/command/setAuditConfig/)
and [logApplicationMessage](https://www.mongodb.com/docs/v8.0/reference/command/logApplicationMessage/).
The manual lists Community compatibility, so audit-enabled execution
remains unverified. The manual marks
[shardConnPoolStats](https://www.mongodb.com/docs/v8.0/reference/command/shardConnPoolStats/)
as removed in 5.0 and
[unsetSharding](https://www.mongodb.com/docs/v8.0/reference/command/unsetSharding/)
as internal. Both were absent in standalone, config and router probes.

The zone management release with digest prefix `1855706eb70ba91d` passed
2,296,155 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 15:25 UTC on 2026-12-20.

## Compare the complete command lists for both listeners

The inventory in `tests/mongodb/command_discovery.json` separates
advertised names and omissions for each listener. At this checkpoint,
the direct listener advertised 130 of the 287 names returned by the
MongoDB 8.0.38 [listCommands](https://www.mongodb.com/docs/v8.0/reference/command/listCommands/)
probe. The embedded router advertised 145 of 169. The comparison checks
every advertised descriptor, with parameter names checked against the
implemented parameter sets. Use `tests/mongodb/report.py --show-missing`
inside the test container to see the current gaps. Discovery alone does
not establish command or option parity.

Added the missing `collMod` descriptor, corrected member `mapReduce`
admission, and isolated authentication settings, TLS rotation and
runtime parameters between the embedded router and the config member.
Credential generation still uses the member's password policy. Tests
cover independent certificate rotation and incremental transport mode
changes on each endpoint. Remote shards, most server parameters,
unlisted aliases and full help output remain open.

Build `017c30ee` passed 19,712 comparisons in 25 live suites, 32 TLS
checks and 1,150 single-member, 311 three-member and 3,410 router
comparisons. The router results include 1,376 authorization checks.

Tree `b87667588affc0242fc4275f8107429e2de99f8c` passed formatting, strict
Clippy and 1,026 native tests. The driver suite verified binary SHA-256
`a6231e22f85651f7142c5c21391d28825c36a4e5a5b04ca28e97c400165c8138`.
It passed 409,756 comparisons in 370 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 32 TLS comparisons.
The same binary passed 1,150 single-member, 311 three-member and
3,410 config-shard router comparisons. The native and Node.js
discovery tests initially used fixed command counts that predated
the collMod descriptor. Both now check command names. The final
driver run reused the verified native build after a test-only change.

## Publish secondary aggregation results on the primary

Linux loopback voters now evaluate the source of
[$out](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/out/)
and [$merge](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/)
on the selected secondary. Collection output from
[mapReduce](https://www.mongodb.com/docs/v8.0/reference/command/mapreduce/)
uses the same writer. A secondary sends the last stage and an anonymous
file descriptor to the elected primary over a local Unix socket.
The transport checks the operating-system user and authenticates both
peers with a key rotated on each election. The primary pins the target
generation after comparing visible options and indexes, rechecks it at
publication and honors cancellation while waiting for a backup lock.

Tests inspect stored data and replies for deferred execution, original
write concerns, script output modes, validation, collation, per-voter
source data, time series, stale catalogs, permissions and causal reads
while local application is paused. The Node driver checks which member
receives the request on both sides of a failover. The fast build
`da1edc6a` passed 13 focused output tests, strict Clippy, 11,116
comparisons in 22 live suites, 1,150 single-member comparisons and
432 three-member comparisons including 59 authorization checks.

This forwarding path is limited to the fixed Linux loopback voter
profile. Readers can lag after a successful reply. A caller requiring
read-your-writes can use a causal read. Multi-host forwarding,
non-Linux voters, exact partial progress for large interrupted merges
and combined DDL, failover and crash races remain open.

The authorization release with digest prefix `30560bd1d53a5104`
passed 2,296,155 Python comparisons and 110 Node scenarios across
107 scripts at 16:26 UTC on 2026-12-20. An initial run received the
namespace-only response permitted by nonblocking time-series statistics.
The retry reused completed groups and verified the original binary.
The later statistics test adjustment bounds the wait for idle metrics.

## Server-generated identifiers and search index discovery

At this checkpoint the direct listener advertised 133 of 287 command
names and the router 148 of 169. `features` reports the process bytes of
[ObjectIds](https://www.mongodb.com/docs/v8.0/reference/bson-types/#objectid).
The reset option requires the cluster action `oidReset`. Routed inserts
and bulk inserts use the router prefix. Upserts and terminal
aggregation writes use the member prefix. `connPoolSync` checks the
cluster action on the empty MongoDB egress pool. Distributed pool
synchronization, internal identifiers and concurrent resets need more
coverage.

`listSearchIndexes` joins the other three index management commands.
The Community profile validates the command and returns the search
configuration error. An external search service and successful
[search index listings](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/listSearchIndexes/)
remain open. Captured traces include 985 search management cases and
486 server status and command cases with OP_MSG sequences. Both
storage backends passed replay. Build `1b8ab50c` passed 12,359
comparisons in 19 live suites, 32 scripting checks, 1,167 single-member
comparisons and 3,734 router comparisons including 1,680 authorization
checks.

The unsharding release with digest prefix `855ec9964302575a` passed
2,296,271 Python comparisons and 110 Node scenarios across 107 scripts.
It finished at 16:20 UTC on 2026-12-20.

## Index selection and split boundaries

The member advertises 136 of the 287 pinned names. The router advertises
150 of 169. A name in this list records a handler and descriptor, with
remaining behavioral gaps in the inventory.

`checkShardingIndex` reports why each visible index cannot support a
[shard key](https://www.mongodb.com/docs/v8.0/core/sharding-shard-key-indexes/).
A split scan can use a multikey index. Both passes deduplicate records
by locator using the spillable record set. Sampled BSON keys preserve the
indexed element, dotted field names and hashed values. Forced `split` and
[`splitVector`](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/db/s/split_vector.cpp)
share the median calculation. Size targets use raw BSON byte totals from
the same snapshot. [`autoSplitVector`](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/db/s/auto_split_vector.cpp)
can adjust the last three boundaries to avoid a small final range.

The 719 captured requests passed in memory and on Mako. Build `b4b594d6`
passed strict Clippy, 12,101 comparisons in 13 suites, 1,170 single-member
comparisons and 4,940 router comparisons including 1,905 authorization
checks. The router run includes 976 boundary and admission checks across
the router and config member. An initial run stopped when the test
replaced a member address with the shard record. The corrected test
passed with the original binary. Multi-owner scans, stress near the reply
size limit, concurrent chunk movement and reverse internal requests
remain open.

Expanded role tests in the placement history work later exposed one
permission error. This commit includes the correction to require the
cluster action `splitVector` for `autoSplitVector`. The original staged
test results predate that one-line change. Build `382dd05e` verified
it with 24 role profiles and the full router suite.

Tree `0b3a40a16287683b5623aeb177e34c23c8db5b4d` passed formatting, strict
Clippy and 1,035 native tests. The same snapshot produced binary SHA-256
`d5f78c27f015f307f261f348cb7c6ef99f53bf78c1a0f1f4ee68336242b75017`.
It passed 411,685 comparisons in 372 live suites against MongoDB
8.0.38, the regular and strict PyMongo and Node.js restart scenarios,
685 authorization checks, 15 authentication settings, 32 scripting
checks and 32 TLS comparisons.
The same build passed 1,170 single-member, 432 three-member and
4,940 router comparisons on the tree before the grant correction.

## References

- [MongoDB 8.0 commands](https://www.mongodb.com/docs/v8.0/reference/command/)
- [MongoDB 8.0 operators](https://www.mongodb.com/docs/v8.0/reference/operator/)
- [MongoDB 8.0 projection operators](https://www.mongodb.com/docs/v8.0/reference/operator/projection/)
- [MongoDB 8.0 limits](https://www.mongodb.com/docs/v8.0/reference/limits/)
- [MongoDB driver specifications](https://github.com/mongodb/specifications)
- [MongoDB 8.0 BSON envelope limits](https://github.com/mongodb/mongo/blob/v8.0/src/mongo/bson/util/builder.h)
- [MongoDB 8.0 BSON comparison rules](https://www.mongodb.com/docs/v8.0/reference/bson-type-comparison-order/)
- [MongoDB 8.0 renameCollection](https://www.mongodb.com/docs/v8.0/reference/command/renamecollection/)
- [MongoDB 8.0 dropDatabase](https://www.mongodb.com/docs/v8.0/reference/command/dropdatabase/)
- [MongoDB 8.0 releases](https://www.mongodb.com/docs/manual/release-notes/8.0/)

## Progress

- Created an isolated worktree from the committed Mako baseline; existing main
  checkout edits remain untouched.
- Inspected Rust storage contracts and identified the document-size and worker
  lifetime constraints above.
- Pinned and checksum-verified the public MongoDB 8.0.38 reference binary and
  Node 24.15.0. Pinned PyMongo 4.18.0 and Node MongoDB driver 7.7.0.
- Added a container test runner and an initial inventory of 160 command reference
  entries. No complete-support claim is made; option/operator audits remain open.
- Passed 15 Rust tests covering framing, TCP behavior, storage durability,
  rollback, pagination, and concurrent `_id` uniqueness. Formatting and package
  Clippy checks passed. Two existing dependency dead-code warnings remain.
- Passed 13 Python protocol comparisons, document scenarios against both servers,
  and four Node driver scenarios covering ordinary and Stable API connections.
  Document scenarios cover BSON types, ordered/unordered insert results, point
  reads/deletes, pagination, limits, cursor cleanup, and duplicate keys.
- Closed the initial document/batch byte gaps. MongoDB 8.0.38 and Mako pass
  exact 16 MiB inserts through document sequences and command-body arrays,
  point reads, scans, oversized write errors, and four 9 MiB documents fetched
  across batches. The local full-size document also survives a durable reopen.
- The container suite now includes STO's 15 codec/behavior tests because the
  shared command allowance changed. Package formatting and Clippy checks pass.
- Added exact numeric `_id` equality for Int32, Int64, Double, and Decimal128.
  A 43-value differential matrix checks inserts, duplicate errors, reads, and
  deletes around precision boundaries, signed zero, infinities, NaN, and tiny
  values. Numeric identifiers retain their BSON types after storage and reopen.
- Added complex identifier equality, including ordered objects, nested arrays,
  JavaScript scopes, and DBRef values. A 35-case differential matrix checks
  duplicate detection, literal/`$eq` lookup, deletion, and invalid identifiers.
  Root arrays, regex and undefined values return error 53; invalid dollar fields
  return error 52. Deprecated BSON types still need wire-level conformance cases.
- Added large identifier storage. Five differential cases cover the inline-key
  boundary, large strings, objects and binary values, plus an identifier that
  fills an exact 16 MiB document. Tests check equivalent nested numeric values,
  duplicates, lookup, scan continuation and deletion. Rust tests also cover
  durable reopen and a forced digest collision.
- The maximum-size identifier uses `Database.command` for point reads/deletes
  in the differential test. PyMongo's `find_one` rejects that command envelope
  locally even against the reference server. Binary subtype 0 round trips are
  compared as BSON bytes because PyMongo decodes that subtype as Python bytes.
- Added collection UUID metadata with backward reading of the original catalog
  format. Basic create is idempotent. Collection listings preserve a snapshot;
  drop removes the catalog entry and persists a resumable cleanup marker.
  Renames atomically move namespace mappings, preserve UUIDs within a database,
  and assign a new UUID across databases. Rollback and restart tests pass.
- Added differential catalog scenarios and Node collection helpers. Tests cover
  drop-and-recreate, rename target conflicts, replacement, cross-database moves,
  zero-size point-query batches and cursor invalidation. A cursor can resume
  after a same-database rename away and back before `getMore`; the reference
  demonstrates that behavior. Strict Stable API v1 rejects rename with code 323.
- Added atomic database drops through persisted database generations. A durable
  job scans the old catalog in bounded transactions and queues document cleanup.
  Repeated drops, recreates, cross-database renames, rollback and restart are
  covered. Database generation tombstones remain to prevent legacy records from
  becoming visible again. Admin drops are rejected on the standalone endpoint.
- Catalog snapshots now stream into anonymous temporary files, with bounded
  read buffers and batches. A 45,000-collection test exceeds 16 MiB and verifies
  filtering, continuation and snapshot preservation after a database drop.
  Maintenance expires idle cursors even without new requests. The later cursor
  admission audit removed the shared registry memory cap. Temporary disk capacity and the local
  storage gate still limit large listings. General filters and options remain.
- Added database-drop comparisons through both Python and Node drivers, including
  Stable API v1, cursor invalidation, catalog snapshot preservation and numeric
  command arguments. The reference truncates doubles but rounds Decimal128
  arguments to nearest with ties to even; boundary cases check that distinction.
- Added a shared predicate parser and matcher for find, delete and catalog
  listings. It covers field equality, range comparisons, membership, logical
  operators, existence, size, all-elements and element-match predicates.
  Dotted traversal distinguishes missing fields from paths with no candidates
  through arrays; explicit numeric components preserve array-position rules.
- Added exact numeric ordering with bounded arbitrary-precision integers for
  Decimal128 and Double comparisons. Predicate NaN handling, BSON type brackets,
  nested object/array ordering and deprecated binary subtype lengths follow the
  reference cases. Simple `_id` equality retains its existing direct lookup.
- Deletions parse all predicate branches before changing data and commit each
  matching document separately. Tests cover rollback, invalid clauses that would
  otherwise short-circuit, one/all limits, and refusing continuation after a
  collection is dropped and recreated. Filtered reads also cover large batches.
- Added an initial inventory of 30 query operators, with 16 partial and 14
  pending. Collation, regex matching, type and bit predicates, geospatial and
  expression operators, parser limits and deprecated BSON cases remain open.
- A 711-case differential matrix checks predicates and input errors against
  MongoDB 8.0.38. Python and Node driver tests also exercise filtered reads,
  catalog filters and matching deletes, including Stable API connections.
- The MongoDB crate now passes 29 Rust tests, alongside 15 STO tests. Python
  protocol, document, identifier, boundary and catalog scenarios pass; all four
  Node driver scenarios, now including catalog helpers, also pass.
- Added inclusion/exclusion projections, nested paths and arrays, find `$slice`
  and `$elemMatch`, field references, literals, array/object expressions and
  expression `$slice`. Projection comparisons preserve BSON bytes so incorrect
  field order and type changes cannot hide behind dictionary equality.
- The projection matrix now has 270 cases. Constant expressions are evaluated
  during planning, so invalid constants fail even on an empty collection;
  expressions that need a document remain deferred until a row is read.
- Batch accounting now uses projected sizes. Tests check several large source
  documents fitting one small output batch, the exact 16 MiB + 16 KiB result
  boundary, oversized computed containers, slicing before output expansion,
  and deferred projection errors invalidating cursors. A query limit does not
  evaluate projections on later rows.
- Projection and expression inventories now participate in the completeness
  gate. Positional projection, metadata, the full expression inventory and
  remaining parser/nesting cases remain explicit gaps. Intermediate expression
  size semantics need a wider audit as more expression operators are added.
- Added compound BSON sorting, correlated keys from shared arrays, numeric array
  positions and ambiguity errors. Sort planning checks the tested key-count
  limit and preserves the reference's literal `_id` fast path. Find numeric
  counts accept the tested floating-point and Decimal128 coercions.
- Sorting now spills bounded runs to anonymous files and merges two runs at a
  time. Small limits prune runs to `skip + limit` candidates. Tests exceed the
  memory budget, check `allowDiskUse: false`, drain large byte-limited batches,
  and verify collection-drop invalidation of materialized sorted cursors.
- Simple field projections can precede a sort when they preserve its sort
  fields. Other projections remain deferred; computed projections run after
  skip and limit so excluded rows do not raise expression errors. Dotted and
  computed projection planning, index-backed sorts and precise sort memory/error
  behavior remain open, as do metadata sorts and collation.
- The sort/pagination matrix now covers 678 cases against MongoDB 8.0.38,
  including BSON ordering, numeric coercions, array keys, sort-field preservation
  by projections, memory errors, spills and cursor continuation. Node driver
  scenarios exercise sorting, skip, limit and `allowDiskUse` with plain and
  Stable API connections. The crate has 31 Rust tests, alongside 16 STO tests.
- Profiling the combined suite found repeated RocksDB seeks and decompression
  in one-row scans during sorting. A native read-only visitor now streams the
  collection through one iterator without retaining its values. Tests cover a
  range larger than the materialized scan cap, early stop, phantom validation
  and rejection of staged writes.
- Added `$natural` sorts and hints in both directions, including strict numeric
  validation, conflicting-direction errors and explicit collection-scan plans.
  Natural order follows each engine's physical storage order. Index hints remain
  pending alongside the index catalog and planner.
- Cursor batches now use one native iterator in either direction. Their shared
  collector retains count/byte limits and avoids evaluating projections beyond
  the requested count. Public mutable storage scans still merge staged writes.
  Reverse continuations work with maximum-length keys and hashed identifiers.
- The natural-scan matrix adds 513 reference cases for direction, filtering,
  skip/limit, hints, projection errors, cursor invalidation and large results.
  Node tests exercise natural sorts and hints on plain and Stable API clients.
- Added `$type`, `$mod` and all four bit predicates to the shared matcher.
  Type tests distinguish deprecated BSON values. Remainder arithmetic uses
  checked truncation toward zero, including Decimal128 values at i64 bounds.
  Bit tests use exact integers, sign extension and zero-extended binary strings.
  Legacy binary subtype 2 includes its embedded length in the bit string.
- Binary masks retain bytes; position masks retain positions. Numeric tests
  collapse positions above 63 onto the sign bit, so large bit positions do not
  require large allocations. Differential cases cover multi-megabyte masks,
  deferred cursor reads, nested arrays, input errors, projections and deletes.
- Six more query operators now have partial support, leaving 22 partial and
  eight pending. Full BSON/parser errors remain under audit, including exact
  error messages and combinations with future query operators.
- The type/modulo/bit matrix passes 1,321 comparisons with MongoDB 8.0.38.
  The full container suite passes 32 MongoDB-crate tests, 16 STO tests, the
  existing differential matrices and all four Node driver scenarios. Node
  scenarios exercise the new predicates with plain and Stable API connections.
- Added PCRE2 regex predicates, option parsing and regex operands in `$in`,
  `$nin`, `$all` and `$not`. Explicit `$eq` still treats a BSON regex as a value.
  Option order, duplicate flags and duplicate-option errors follow the tested
  reference cases. Invalid patterns fail during parsing, even on missing
  collections or branches that could otherwise short-circuit.
- The container wrapper builds a checksum-pinned PCRE2 10.40 archive with
  MongoDB's match/depth limits. The crate requires that version through
  `pkg-config`. Matching checks UTF-8 boundaries for every capture and returns
  the reference error when a capture splits a character. Execution errors
  invalidate the cursor; match/depth-limit failures are nonmatches.
- Initially added conservative cursor retention estimates for compiled regexes
  and `$elemMatch` projections. The later cursor admission audit removed the
  shared registry cap because it rejected plans accepted by MongoDB. Differential
  tests now cover concurrent regex cursors and their cancellation. Complete
  resource accounting and query cancellation remain open.
- The regex matrix covers 1,123 reference comparisons. Added `$options` to the
  inventory as a regex modifier, bringing the inventory to 31 entries with
  24 partial and seven pending. Parser/BSON auditing and query optimizer error
  ordering remain explicit gaps.
- Raw BSON comparisons exposed option sorting in the BSON library's reader
  and writer. A shared codec now preserves regex option order through wire
  messages, storage, identifiers, projections and sort files, including nested
  arrays and JavaScript scopes. Tests compare raw response bytes and force
  spilled merges with regex sort keys.
- The full container suite passes 35 MongoDB-crate tests, 16 STO tests, all
  existing differential matrices and four Node scenarios with plain and
  Stable API connections. The compatibility gate continues to report incomplete.
- Added positional find projections such as `{"items.$": 1}`. The matcher
  records array offsets through dotted paths, element-match predicates and
  the supported leaf predicates. Explicit numeric positions, whole-array
  matches, negation and disjunction retain their tested offset behavior.
- Positional queries normalize conjunctions and eligible same-field equality
  or regex disjunctions. Shared field paths avoid copying long paths for every
  condition. This is not a complete query optimizer; remaining rewrites and
  combined error ordering stay in the compatibility inventory.
- Sorted cursors retain the query needed to recover offsets from original
  documents. Positional projection prevents sort pruning from discarding query
  fields. Tests exercise pagination, skip, limits, zero-sized first batches,
  cursor invalidation on execution errors and forced temporary-file merges.
- Projection narrows the selected array before checking its containing
  document's output size. Large-array tests combine positional selection with
  computed fields that still read the original document. Intermediate computed
  array sizes require a wider audit as expression support grows.
- The positional matrix passes 2,262 reference cases, including per-document
  checks so an early error cannot mask later mismatches. Three of the four
  projection operators now have partial support; metadata remains pending.
  The container suite passes 36 MongoDB-crate tests and 16 STO tests, the
  existing matrices and four Node driver scenarios with plain and Stable API
  clients. Full compatibility remains incomplete.
- Added the `update` command with replacements, `$set`, `$unset`, `$setOnInsert`
  and positional `$` paths. Statement envelopes are validated before writes;
  semantic failures are indexed write errors. Replies include matched and
  modified counts and upserted identifiers, including no-op updates.
- Each document update builds and validates its result before writing through
  STO. Multi-updates preserve earlier committed documents if a later document
  fails, while discarding that failed statement's response counts. Continuation
  checks the collection generation. Upsert matching and insertion share one
  transaction, including collection creation and duplicate-key validation.
- Upserts extract query equalities and reject conflicting inferred paths.
  Replacements inherit an omitted `_id`; modifier updates reject changes to an
  existing `_id` even when numeric values compare equal but BSON types differ.
  Dotted paths create objects or extend existing arrays with bounded padding.
  Tests compare stored BSON bytes to preserve field order and numeric types.
- Storage tests cover rollback after a staged update, persistence after reopening,
  collection recreation and concurrent upserts. Driver cases cover replacements,
  positional mutation, no-op counts, upserts and collection bulk writes.
  Boundary cases exercise large hashed identifiers and exact-size output.
- Added 22 update operators and modifiers to the compatibility inventory and
  completeness gate. Four now have partial support. Remaining query optimizer
  rewrites affect upsert equality extraction; parser, DBRef, depth, path alias,
  combined error ordering and resource audits remain open. An oracle probe with
  both `a.01` and `a.1` against an array terminated the pinned reference process;
  this alias combination needs separate investigation, outside the normal suite.
- The update matrix passes 879 reference comparisons. The full container suite
  passes 38 MongoDB-crate tests, 16 STO tests, all existing differential matrices
  and four Node driver scenarios with plain and Stable API clients. Formatting
  and Clippy pass. The compatibility gate continues to report incomplete.
- Added `$inc`, `$mul`, `$min` and `$max` updates. Numeric operations promote
  BSON types, reject integer overflow and preserve the original representation
  when the result is a no-op. Min/max use the shared BSON comparison rules;
  collation-aware comparisons remain pending.
- Decimal128 addition and multiplication use exact integer intermediates and
  nearest-even rounding. Tests cover precision, exponent alignment, underflow,
  overflow, noncanonical values, NaN payloads and signed zeros. Double inputs
  first round to Decimal128, then quantize to fifteen significant digits.
  Binary NaN sign and payload selection are explicit, so they do not depend on
  compiler choices for floating-point NaN propagation.
- Update results now record semantic modifications as well as byte changes.
  NaN arithmetic remains a write even when its output bytes match the original.
  The same rule protects immutable `_id` fields and validates changed root
  dollar fields. A storage test checks commit positions and persistence after
  reopening; true no-op updates stay read-only.
- Eight update operators/modifiers now have partial support. Parser and
  combined-error audits, remaining command options, resource accounting and
  distributed behavior remain open.
- Loading arithmetic fixtures after large-document tests exposed repeated
  decompression of 16 MiB values during small metadata reads. The MongoDB store
  now opts into 1 KiB target blocks, early boundaries and ten-bit whole-key
  Bloom filters, without changing cache, write-buffer or compaction budgets.
  Filters add space per key and smaller blocks add index entries. Other STO
  callers retain the default layout. Checkpoint installation retains the selected policy;
  existing SST blocks remain readable and are not rewritten on open.
- A native regression test measures block bytes read from a cold cache instead
  of relying on a timing threshold. It checks zero-, eight-, sixteen- and
  sixty-four-byte metadata values plus an absent key between metadata and a
  large value. Each metadata lookup reads less than 16 KiB of compressed blocks;
  the test also checks that the full 16 MiB value remains intact.
- Repeated reference upserts exposed nondeterministic ordering of fields inferred
  from query equalities. A 500-request probe produced both `a,b` and `b,a` for
  the same query. The update matrix marks the two affected query shapes and
  normalizes only those inferred root fields within their existing slots.
  Their BSON values, nested field order and update-created field order remain
  checked. MongoDB's [equality map](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/update/path_support.h)
  and [insertion loop](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/update/path_support.cpp)
  explain the observed variation. Mako retains deterministic seed ordering.
- The full container suite passes 39 MongoDB-crate tests, 16 STO tests and
  27 RocksDB adapter tests, plus 6,286 arithmetic reference comparisons, all
  previous differential matrices and four Node driver scenarios. Arithmetic
  fixture loading retains the normal five-second socket timeout after the
  full preceding large-document workload. Formatting and Clippy pass for all
  three crates. The compatibility gate continues to report incomplete.
- Added `$rename`, `$currentDate` and `$bit`. Rename reserves source and target
  paths, runs in destination order, moves values across objects and rejects
  array traversal. Missing sources are no-ops. Bit updates accept Int32/Int64,
  preserve or promote width and apply operations in operand order.
- Immutable and root-dollar validation now runs during field execution.
  Rename validates the destination even when its bytes already equal the moved
  value, then removes the source. This preserves the tested error ordering
  before later fields execute.
- Current-date values count as writes even when their milliseconds are unchanged.
  A frozen-clock storage test verifies commit positions and durable bytes.
  Timestamps share a local counter across connections and consume ticks before
  path, padding or later field failures. Native tests cover concurrent ticks,
  backward time, rollover and exhaustion. Full server clock behavior across
  restart, clock corrections and replication remains an audit item.
- Differential current-date cases check generated values against request-time
  bounds before normalizing their absolute time. Timestamp normalization retains
  relative order. Separate cases check exact tick consumption on failures and
  uniqueness across concurrent connections. Other fields retain their BSON
  values and order. Eleven update operators/modifiers now have partial support.
- The full container suite passes 42 MongoDB-crate tests, 16 STO tests and
  27 RocksDB adapter tests, plus 3,710 field-update reference comparisons,
  all previous differential matrices and four Node driver scenarios.
  Formatting and Clippy pass. The compatibility gate remains incomplete.
- Repeated fixture deletion after the large-document workload exposed another
  decompression cost. Snapshot scans checked bounds after seeking, so an empty
  range could load a neighboring large value. Scans now pass native lower and
  upper bounds through options owned by each iterator, and stop before moving
  beyond their row limit. Shared snapshots retain immutable read options.
- The MongoDB block policy now retains each data block's full first and last
  keys in its index. Shortened separator keys could select a preceding large
  block when seeking into a gap. The counter regression reproduced a 786,984-byte
  compressed read for an empty range just after that block. Keeping full keys
  and passing native bounds avoids this read. Indexes use more space, especially
  with long keys. Existing SSTs remain readable; reopening does not rewrite them.
  See RocksDB's [index options](https://github.com/facebook/rocksdb/blob/v8.9.1/include/rocksdb/table.h).
- The cold-cache regression now covers bounded scans, gaps on both sides of a
  large value and early row limits. Each reads less than 16 KiB of compressed
  blocks beside a 16 MiB value. A separate test shares one snapshot across concurrent scans
  with different bounds, verifies both index formats and preserves snapshot
  contents after later writes. It also exercises callback errors and panics.
  Reverse seeks still may load a block beyond an endpoint in RocksDB 8.9.1;
  their result bounds are checked without claiming the forward read limit.
- The corrected storage policy passes the full container suite: 42 MongoDB-crate
  tests, 16 STO tests, 28 RocksDB adapter tests, all differential matrices and
  four Node driver scenarios. Formatting and Clippy pass for all three crates.
  The compatibility gate remains incomplete.
- Added `$push`, `$addToSet`, `$pop`, `$pull` and `$pullAll`, plus `$each`,
  `$position`, `$slice` and `$sort`. Push inserts, sorts and slices in a fixed
  sequence regardless of modifier field order. Set membership shares the exact
  BSON equality encoding, preserving existing duplicates, numeric widths and
  the first representation of each appended value.
- Pull distinguishes literal values, object predicates and value predicates.
  It reuses the query matcher with parser restrictions for special query
  features. Root `$ref`, `$id` and `$db` predicates compare their values literally,
  including objects that contain operator-looking fields.
- Array removals skip root-dollar storage validation while retaining immutable
  identifier checks. Push tracks forced writes separately from forced validation:
  sorting an empty array validates the field but leaves the document unmodified,
  while sorting a nonempty array counts as modified even if its bytes stay equal.
  Native storage tests check commit positions, failure rollback and durable reopen.
- Passed 3,279 array-update reference comparisons covering parsing, combined
  modifiers, nested paths, positional updates, upserts, immutable fields,
  multi-document failures, stored BSON and write counts. Larger cases check
  deduplication/removal and exact 16 MiB documents, including rejection of an
  oversized result without changing the committed value. Large sorts with equal
  keys check ordering and BSON membership because tie order is unspecified.
  Twenty update operators/modifiers now have partial support. Collation,
  remaining pull predicates, full parser/error ordering and resource audits remain.
- The full container suite passes 43 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, all earlier differential matrices, 3,279 array-update
  comparisons and four Node driver scenarios. Formatting and Clippy pass for
  all three crates. The compatibility gate remains incomplete.
- Added all-element `$[]` and filtered `$[identifier]` update paths, including
  nested arrays and positional `$` combinations. Filter parsing validates
  identifiers, duplicate definitions, unused filters and restricted operators.
  Envelope type errors abort a batch; semantic errors obey its ordered flag.
  Null filters follow the reference server's omission behavior.
- A recursive update tree shares unchanged branches when merging filters that
  select the same element. Static object/array conflicts fail during parsing;
  dynamic overlaps fail only when their branches select the same element.
  Filters read the document before mutation, so earlier changes do not alter
  later membership. Two passes detect all filter errors before mutating an
  array without retaining every element/filter match combination. This trades
  repeated matching work for bounded selection memory.
- Timestamp probes check element and field execution order, overlap failures,
  positional failures and regex errors while selecting elements. `$setOnInsert`
  still validates dynamic array paths when updating an existing document.
  Updates below an existing dollar-prefixed root no longer revalidate that
  parent name; creating or directly updating the root still validates it.
- All 22 inventoried update operators/modifiers now have partial support.
  Pipeline updates, collation, remaining filter predicates and the full parser,
  error ordering, path merging and resource audits remain open.
- The full container suite passes 44 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, plus 3,953 array-filter comparisons, all earlier
  differential matrices and four Node driver scenarios. The new cases include
  10,000-element nested updates, exact 16 MiB documents, oversized rollback,
  timestamp consumption, null filters and updates beneath dollar-prefixed roots.
  Native checks cover commit positions and durable reopen. Formatting and
  Clippy pass for all three crates. The compatibility gate remains incomplete.
- Added the six update pipeline stages: `$set`/`$addFields`, `$project`/`$unset`
  and `$replaceRoot`/`$replaceWith`. They use aggregation projection rules,
  including nested-array traversal, same-stage expression snapshots and ordered
  field construction. Stages execute sequentially; final identifier validation
  and storage publication stay in the existing per-document transaction.
- Pipeline execution preserves numeric identifier widths, missing-identifier
  restoration and the reference's pre-reordering modification counts. Literal
  replacements can retain dollar-prefixed root fields. Upserts seed query
  equalities before applying the pipeline. Constant expression failures occur
  when a matching document executes, unlike find's constant folding.
- Non-object pipeline entries are command-envelope errors. Malformed stage
  names and shapes are reported as command errors after ordered/unordered batch
  execution, including when ordered execution stopped before that statement.
  Reference probes and stored-BSON comparisons establish these distinct timings.
- Expressions now use shared values with cached logical BSON sizes and depths.
  Large intermediate payloads can be removed by later stages without copying
  every occurrence. Dotted projections memoize repeated shared subtrees within
  a stage. Saturating arithmetic prevents logical-size overflow from becoming
  an allocation. Final BSON size, builder size and depth checks precede
  materialization. Array expressions enforce a logical memory budget; exact
  allocation accounting for object caches, opaque values and combined resource
  failures remains an audit item.
- Added `$$NOW`, standalone `$$USER_ROLES`, and clock/search metadata handling.
  `$$NOW` stays fixed across stages and every document in a statement. On the
  standalone reference, `$$CLUSTER_TIME` becomes available after a timestamp
  update initializes the local clock. Expressions snapshot that value without
  consuming a tick, and find cursors retain it across later `getMore` calls. Command-level bindings, `let`, `c`, replica-set variables and
  remaining expression operators are still pending.
- Expanded the inventory to 150 expressions and 47 stages using the official
  [expression index](https://www.mongodb.com/docs/v8.0/reference/mql/expressions/)
  and [stage index](https://www.mongodb.com/docs/v8.0/reference/mql/aggregation-stages/),
  with name recognition checked against 8.0.38. The six update-capable stages
  remain partial; the `aggregate` command and full inventory/scope audit remain
  pending. Known unimplemented operators fail explicitly.
- The combined workload exposed a connection-thread stack overflow while
  reading a deeply nested pipeline result. Connection workers now reserve
  explicit 8 MiB stacks for the recursive BSON library and response construction,
  with the existing default limit of 32 active connections. This avoids relying
  on platform defaults and incidental native thread-stack reuse.
- The full container suite passes 46 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, plus 4,719 pipeline comparisons, all earlier
  differential matrices and four Node driver scenarios. Pipeline cases cover
  stage composition, byte-preserving no-ops, rollback, upserts, batch failures,
  16 MiB/serialization boundaries, shared intermediate values, expression
  memory limits, maximum depth, fresh connection reads and clock snapshots.
  Formatting and Clippy pass for all three crates. The compatibility gate
  remains incomplete.
- Added `$and`, `$or`, `$not`, `$cond`, `$ifNull` and `$switch` to computed find
  projections and update pipelines. They retain exact numeric truthiness,
  missing/null distinctions, BSON result types and lazy runtime branches.
  Argument validation preserves the tested error precedence and codes.
- Find optimization visits conditional children separately from runtime
  execution. `$switch` optimizes its default first, removes constant false
  cases without visiting their results, and stops at a constant true case.
  A switch with no possible branch or default reports 40069 during optimization;
  a runtime switch with no matching case reports 40066. Boolean constant folding
  and `$ifNull` pruning preserve their own tested evaluation order.
- Conditional operands and expression `$slice` can consume intermediate values
  larger than the final BSON limit. A 24 MiB shared array can become a Boolean
  result or a smaller slice. Array expression memory checks still run before
  later stages reduce a value. The general resource and deprecated BSON audits
  remain open.
- The full container suite passes 47 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, plus 8,175 conditional expression checks, all earlier
  differential matrices and four Node driver scenarios. New cases compare BSON
  results, write counts, parse/runtime errors, ordered batches, cursor failures
  and large shared intermediates. Native checks cover commit positions, no-ops,
  rollback and durable BSON types. Formatting and Clippy pass. Nine of the
  150 inventoried expressions now have partial support; the completeness gate
  remains false.
- Added the seven comparison expressions and `$expr` filters. Comparisons walk
  shared arrays and objects directly, preserve BSON type ordering and exact
  numeric equality, and memoize equal container pairs. Missing and undefined
  compare equal and sort before null. The native sharing test covers repeated
  intermediate objects whose logical size exceeds the addressable BSON size.
- Query expressions share per-command or per-statement clock snapshots with
  projections and update pipelines. A document's expression representation is
  built lazily and reused across its predicates. Parsing finishes before query
  optimization; find also parses the projection before optimizing the filter
  and then the projection. Catalog filters retain runtime expression behavior.
  Restricted upsert, array-filter, element-match and positional projection
  contexts preserve their tested error codes.
- Identifier-sorted expression filters execute as sorted rows are consumed,
  preserving tested first-batch/getMore error timing, skip and limit behavior.
  Forced collection scans still evaluate filters before a blocking sort. The
  implementation currently builds a temporary ordered stream; a persistent
  identifier-order index and its complete memory/concurrency behavior remain
  open. The existing sort memory and disk-use policy still applies.
- Multi-delete staging now uses the reference's default ten-document and
  2 MiB targets. Reference probes measured the 144-byte fetched-document
  overhead and both sides of the byte boundary. A predicate failure discards
  the current staged transaction while earlier batches remain committed.
  Failed statements contribute zero to the reply's deleted count. Time-based
  draining, configurable staging targets, concurrent mutations and replicated
  delete behavior remain part of the operational audit.
- Upserts create a missing collection before per-statement update/query
  parsing, so failures can leave an empty collection. Command-envelope failures
  still precede creation. Replacement and pipeline upserts now distinguish an
  array identifier from a changed immutable identifier in the tested cases.
- The full container suite passes 50 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, plus 5,071 comparison checks, 6,033 query-expression
  checks, all earlier differential matrices and four Node driver scenarios.
  New cases cover exact BSON types, shared intermediates, parser and optimizer
  ordering, reverse sorts, forced collection scans, clock snapshots and both
  sides of the delete staging byte boundary. Formatting and Clippy pass.
  Sixteen expressions and 25 query operators now have partial support. The
  completeness gate remains false.
- Added `$type`, `$isNumber` and `$isArray` in computed projections, update
  pipelines and query expressions. Their results distinguish numeric BSON types
  and missing, undefined, symbol and DBPointer values. Unary argument parsing
  visits children before arity validation. Evaluation and constant folding
  retain child errors even when the outer result is only a type or Boolean.
- Type inspection works directly on shared values. Differential cases cover
  24 MiB intermediate arrays and objects, and a native test checks containers
  whose logical size exceeds the addressable BSON size without expanding them.
  The focused matrix passes 533 cases covering literals, field paths, query
  predicates, update pipelines, empty collections and malformed arguments.
- The full container suite also passes with the type expressions: 51
  MongoDB-crate tests, 16 STO tests, 28 RocksDB adapter tests, all earlier
  differential matrices and four Node driver scenarios. Formatting and Clippy
  pass. Nineteen expressions have partial support; full compatibility remains
  incomplete.
- Added expression `$arrayElemAt`, `$first`, `$last`, `$size` and `$in` in
  computed projections, query filters and update pipelines. Array access
  preserves element types and distinguishes out-of-range results from nullish
  inputs. Indices use exact numeric conversion and reject non-integral or
  out-of-Int32 values. Both operands run before nullish checks; child parsing
  precedes arity validation.
- Membership compares shared values directly with the existing BSON comparator
  and equal-container memoization. Missing compares equal to undefined and
  different from null. Regex values use literal equality. Array-expression
  elements preserve undefined values while missing elements become null.
- The focused matrix passes 16,221 differential checks covering literal and
  stored BSON types, empty inputs, numeric index boundaries, parser/optimizer
  error order, partial multi-updates, cursor failures, and large intermediates.
  A native test verifies pointer-preserving element access and bounded comparison
  of independently shared values whose logical size exceeds addressable BSON.
  Accumulator forms of `$first`/`$last`, collation and aggregate execution remain
  tracked gaps.
- The full container suite passes 52 MongoDB-crate tests, 16 STO tests and
  28 RocksDB adapter tests, the 16,221 array-expression checks, every earlier
  differential matrix and four Node driver scenarios. Formatting and Clippy
  pass. Twenty-four expressions have partial support; the complete-support gate
  remains false.
- Query predicates now use borrowed views of BSON and shared pipeline values.
  The same walkers preserve array positions, dotted paths, type bracketing and
  runtime expression errors. Object element matches inspect an indexed array
  view without copying its elements. Query operands remain bounded BSON trees,
  so comparing them with a shared input does not expand repeated subtrees.
- Update pipeline transforms now share their parser and value-level execution
  in `pipeline_stage.rs`. Update validation order and lazy expression evaluation
  remain unchanged. Native tests compare both matcher inputs across BSON types,
  paths and predicate errors, and cover shared objects larger than addressable
  BSON. The full container suite passes 54 MongoDB-crate tests, 16 STO tests,
  28 RocksDB tests, all differential matrices and four Node driver scenarios.
  Formatting and Clippy pass.
- Added the collection-backed `aggregate` command with `$skip`, `$limit` and
  `$count`. A bounded native visitor passes each source row through the stage
  counters. The cursor retains its continuation and at most one deferred output.
  Count stages drain and release their source before emitting a result; repeated
  counts and intervening skips/limits preserve empty-input behavior.
- Aggregate cursors track source and output exhaustion separately. A zero-size
  first batch retains a cursor even for a missing collection. Existing sources
  enforce collection incarnation checks until drained; missing sources do not
  begin reading a later recreation. First-batch and getMore limit exhaustion
  preserve the different behavior of simple skip/limit plans.
- The focused aggregate matrix passes 3,448 differential checks covering
  parsing, numeric boundaries, composed stages, Stable API drivers, collection
  changes, explicit cursor removal, 16 MiB output and batch byte limits. Deferred outputs
  retain their fetched contents across intervening document updates/deletes.
  Boundary probes distinguish the initial batch's response-buffer accounting
  from getMore's additional empty resume-token reservation. See the pinned
  [aggregate batch implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/run_aggregate.cpp)
  and [cursor appender](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/find_common.h).
- The full container suite passes 56 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, all 3,448 aggregate checks, every earlier differential
  matrix and four Node driver scenarios. Formatting and Clippy pass. Native
  cases cover count type promotion, single emission, bounded source stopping,
  consumer errors and unchanged read-only commit positions. Fourteen commands
  and nine pipeline stages now have partial support; the completeness gate
  remains false.
- Added aggregate `$match` and the six shared transform stages. Independent
  filters move before projections, with field renames and split conjunctions
  preserving the tested runtime and constant-folding error order. Numeric query
  paths retain their broader parent dependency; expression paths keep literal
  numeric components. Adjacent matches merge without building a deeply nested
  optimizer tree at the 1,000-stage limit.
- Aggregate source queries now buffer separately from residual stages. Source
  batches begin at 32 rows and grow on count boundaries; a pushed limit removes
  the count cap. Source EOF releases collection dependencies while buffered
  results remain readable. Computed projections, simple projections and original
  versus rewritten identifier filters preserve their tested cursor differences.
  See the pinned [source cursor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_cursor.cpp)
  and [source planning](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/pipeline_d.cpp).
- Final aggregate output accepts the additional 16 KiB BSON allowance and 200
  nesting levels. Oversized BSON, builder overflow and nesting overflow have
  separate errors. Shared 24 MiB intermediates can be matched and reduced before
  serialization. One `$$NOW` binding survives all stages and cursor batches.
- The full container suite passes 56 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, 6,331 new aggregate transform/filter checks, all 3,448 earlier
  aggregate checks and every previous differential matrix. Four Node driver
  scenarios include composed transforms and filters under ordinary and Stable
  API connections. Formatting and Clippy pass. Ten aggregation stages now have
  partial support; the inventory remains unaudited and the completeness gate
  remains false.
- Source planning now collects dependencies through residual stages until an
  exhaustive projection, replacement or count. It preserves fields read by
  earlier expressions, merges overlapping paths and treats numeric query paths
  differently from expression paths. Generated source projections prune unused
  fields and validate paths only where the reference requires a projection.
  Inclusion projections, exclusion projections and dependency projections follow
  their tested planning order. See the pinned
  [dependency rules](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/dependencies.cpp).
- Sources that require no fields retain a count and one shared empty document.
  They consume no source byte allowance and remain bounded when a pushed limit
  removes the row cap. Constant projections and empty `$set` stages preserve
  residual execution and its cursor behavior. Differential cases cover nested
  values, numeric paths, parser errors, source pruning, and cursor mutations with
  35 MiB source collections. A native test covers count-only retention and shared
  empty values across 100,000 represented source rows.
- The full container suite passes 57 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, 1,365 source-planning checks, all 6,331 transform/filter
  checks and every earlier differential matrix. Four Node driver scenarios
  include a constant projection after an identifier match. Formatting and Clippy
  pass. The complete-support gate remains false.
- Source buffer accounting now distinguishes BSON-backed documents from computed
  projections. It tracks reserved projection fields, omitted values, nested
  objects and arrays, field-name allocation and source field-cache ownership.
  Reference memory is separate from the existing retained-memory estimate.
  Memoized accounting handles shared intermediates without expanding their
  logical trees. One-byte boundary cases test cursor behavior after collection
  deletion or insertion, including field-order-dependent ownership and pushed
  expression predicates. See the pinned
  [document storage](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/document_value/document.cpp)
  and [projection allocation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/inclusion_projection_executor.h).
- Zero skips are removed after the complete pipeline has passed parsing and
  stage-count validation. They no longer prevent identifier source plans or
  alter their cursor lifetime. Empty added-field stages remain residual.
- The full container suite passes 59 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, all 1,777 source-planning checks and every earlier differential
  matrix. The 412 added checks cover zero skips and source memory boundaries,
  including binary values, decimals, regexes and scoped JavaScript. Four Node
  driver scenarios, formatting and Clippy pass. The inventory remains unaudited
  and the complete-support gate remains false.
- Added streaming `$unwind` with dotted object paths, optional preservation of
  missing/null/empty values and BSON Int64 array indexes. Field order survives
  index-path collisions and removal of empty arrays. Each stage retains one
  shared input and an array position rather than materializing expanded output.
- The executor resumes downstream expansions before upstream work. Limits
  dispose upstream expansions while permitting downstream output, and counts
  can feed new expansions during finalization. Independent matches move before
  unwind; preserving unwinds can push a duplicate limit into the source.
  Adjacent limits coalesce. See the pinned
  [unwind processor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/unwind_processor.cpp)
  and [stage optimization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_unwind.cpp).
- Corrected shared field-path validation: up to 200 components, the expression
  variable's extra component, NUL errors, permitted metadata fields and the
  separate runtime unwind depth check. Differential tests cover aggregate and
  find contexts, nested expansions, count finalization, collection changes,
  1,000-stage pipelines and 27 MiB shared intermediates reduced before output.
- Pipeline-length validation accounts for count expansion and duplicated limits
  after optimization. Parser errors, initial expanded-length errors and constant
  folding errors retain their tested precedence.
- The full container suite passes 60 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, all 2,286 new unwind and field-path checks, and every earlier
  differential matrix. Four Node driver scenarios verify unwind indexes and
  count/expansion composition under ordinary and Stable API connections.
  Formatting and Clippy pass. Eleven aggregation stages have partial support;
  the inventory remains unaudited and the complete-support gate remains false.
- Added aggregation `$sort` with compound BSON keys and separate source and
  residual execution. Shared rows survive until a spill is required. Anonymous
  runs merge with bounded open files, retain requested top rows, preserve regex
  options and release their state when limits dispose upstream work.
- Sorting composes with count finalization and nested unwind. Independent matches
  and sorts move across permitted stages; adjacent sorts and following limits
  coalesce. Literal identifier source plans preserve sort elision, while explicit
  equality and ordinary sort plans retain their tested cursor behavior.
- Source sorts prune only eligible projections that preserve their sort fields.
  Dependencies include the sort fields and the parent array shapes of nested
  computed fields. Differential cases exercise parser precedence, source versus
  residual collection dependencies, large shared keys, disk-use errors and
  spilling. See the pinned
  [sort stage](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_sort.cpp)
  and [key generator](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/index/sort_key_generator.cpp).
- The full container suite passes 62 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, all 1,041 new sort checks and every earlier differential
  matrix. Native tests cover bounded spill merges, top limits, shared values,
  regex preservation and memory errors. Four Node driver scenarios exercise
  source sorts and count/unwind/sort composition under ordinary and Stable API
  connections. Formatting and Clippy pass. Twelve aggregation stages have
  partial support; the inventory remains unaudited and the complete-support
  gate remains false.
- Removed the shared 1,024-cursor and 64 MiB registry limits after reference
  comparisons showed that they reject valid query plans. Sort executors retain
  their individual memory budgets. Find sort buffers now discard unused encoding
  capacity before storage, allowing the tested 90 MiB sort without disk use.
- Find sort and scan cursors defer EOF after a full batch. Blocking-sort limits,
  identifier-plan limits and literal versus explicit identifier equality follow
  their tested exhaustion behavior. Cursor tests include concurrent large plans,
  more than 1,024 open cursors, regex plans, cross-connection continuation without
  sessions, cancellation, memory failures and reuse after cleanup. The reference
  [cursor manager](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/cursor_manager.cpp)
  also has no shared cursor-count or retained-memory admission cap.
- The full container suite passes 63 MongoDB-crate tests, 16 STO tests and
  28 RocksDB tests, all 286 new cursor resource and exhaustion comparisons,
  every earlier differential matrix and four Node driver scenarios. Formatting
  and Clippy pass. The compatibility inventory remains unaudited and the
  complete-support gate remains false.
- Removed the 1,000-document batch cap from find, aggregate, getMore and catalog
  cursors. Find and aggregate keep their default 101-row initial batch; getMore
  with an omitted or zero count and catalog initial batches use only byte limits.
  Batch parsing now follows the tested BSON numeric conversions. getMore requires
  an Int64 identifier, catalog cursors accept null options, and nested cursor
  validation follows input field order. Invalid getMore batch options preserve
  the existing cursor.
- Find, aggregation and catalog cursors share byte accounting for their distinct
  response builders. Boundary cases separate array-key bytes, initial versus
  subsequent response framing, and the empty resume token. Find scans retain
  the projected row fetched beyond the byte boundary, preserving it across later
  updates and deletes. Reference-derived native catalog tests check initial
  conservative array accounting and ordinary getMore accounting. See the pinned
  [find batch builder](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/find_cmd.cpp),
  [getMore builder](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/getmore_cmd.cpp)
  and [catalog builder](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/list_collections.cpp).
- The new cursor batch matrix contains 749 reference comparisons covering large
  counts, typed options, exact byte thresholds, parser precedence and deferred
  rows under mutation, including reverse scans and computed projections.
- Validation passes 64 MongoDB-crate tests, 16 STO tests and 28 RocksDB tests,
  the full differential suite including all 749 new cursor batch comparisons,
  and four Node driver scenarios. Formatting and Clippy pass. The compatibility
  inventory remains unaudited and the complete-support gate remains false.
- Added a durable ordered `_id` index using an AVL tree with small link records
  and separate document references. An 8 KiB comparison prefix handles ordinary
  keys; matching long prefixes compare the complete stored identifier. Exact
  numeric keys preserve equality across BSON number types, signed zero, NaN and
  decimal cohorts. Tree balancing does not duplicate large keys in redo records.
- Inserts and deletes update index records atomically with documents. Startup
  backfills older collections in bounded transactions, retaining durable progress
  across interruption. Index records participate in collection/database cleanup.
  Snapshot point reads avoid retaining document values in STO while preserving
  conflict certification. Native tests exercise balancing, rollback, reopen,
  interrupted backfill, cleanup and exact 16 MiB identifiers with shared prefixes.
- Find and aggregation source sorts on `_id` now traverse the live ordered index.
  Natural hints retain their blocking-sort behavior. Computed projections remain
  residual after identifier index scans, preserving source-cache visibility.
  The new matrix contains 681 comparisons for mutations, mixed BSON/numeric
  ordering, source-cache boundaries, deferred byte-limited rows and 120 MiB sorts
  without disk use. Explicit index hints and secondary index plans remain pending.
- Validation passes 68 MongoDB-crate tests, 17 STO tests and 28 RocksDB tests,
  all 681 new ordered-index comparisons, every earlier differential matrix and
  four Node driver scenarios. Formatting and Clippy pass. The compatibility
  inventory remains unaudited and the complete-support gate remains false.
- Added `_id_` and `{_id: 1}` hints to find and aggregate, plus aggregate natural
  hints in both directions. Input scan order is separate from output sorting.
  Explicit hints disable point shortcuts; natural hints force collection scans
  and blocking sorts. Missing collections skip index-name resolution while
  still validating hint syntax and natural directions.
- Corrected projection placement after source sorts and point-plan EOF with
  explicit equality and projections. Computed projections remain residual after
  any source sort; without sort, skip or limit they can execute in the source
  query even under explicit index hints. Reference explain plans and the pinned
  [pipeline planner](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/pipeline_d.cpp)
  establish this distinction.
- The new hint matrix contains 10,032 comparisons for typed hints, missing
  collections, sort conflicts, point/range filters, projections, limits, live
  mutations, predicate error order and large-sort resource behavior. Node tests
  exercise identifier and natural hints under ordinary and Stable API clients.
- Validation passes all 113 native tests, the complete differential suite
  including the 10,032 hint cases, and four extended Node driver scenarios.
  Formatting and Clippy pass. The inventory remains unaudited and the
  complete-support gate remains false.
- Restricted identifier shortcuts to the reference's exact-bound BSON types.
  Null, arrays, Symbol and DBPointer predicates retain ordinary cursor exhaustion
  and sort validation. This restores deferred EOF, parallel-array sort errors
  and the compound-sort field limit in find and aggregation. Original query
  syntax and ordinary point lookups remain separate from shortcut eligibility.
  See the pinned [indexability rules](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/indexability.h).
- Added 5,904 differential cases covering 22 legal identifier values, explicit
  equality, projections, sort shapes, hints, skips, limits and raw deprecated
  BSON types. All 5,904 cases, 68 MongoDB native tests and four extended Node
  driver scenarios pass, as do formatting and Clippy. The preceding full
  regression run verified the hint increment; this correction has separate
  focused validation. The complete-support gate remains false.
- Added `listIndexes` over the durable ready identifier index, with name and UUID
  lookup, exact index specifications, build-info wrapping and detached catalog
  cursors. UUID lookup streams active metadata and ignores old database epochs.
  Snapshot cursors survive drop, rename, replacement and database drop. Native
  tests check restart identity, unchanged commit positions and rejection of
  unfinished roots. Secondary index catalogs, builds, views, time-series,
  deadlines, causal concerns and the broader option/security audit remain pending.
- The parser follows the pinned
  [listIndexes definition](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/list_indexes.idl)
  and [command implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/list_indexes.cpp).
  Differential cases cover safe boolean flags, Stable API restrictions, typed
  batching, namespace and UUID errors, field-order precedence, raw BSON,
  snapshot lifetime and driver helpers. The new cursor tests also corrected
  `getMore` namespace mismatches to return code 13 without consuming the cursor.
- Full regression validation for `916024d1b` passes 100,038 reported Python
  checks and scenarios, including 1,662 index-catalog cases and the earlier
  5,904 identifier-shortcut cases. All 114 native tests, formatting, Clippy and
  four extended Node driver scenarios pass. Fifteen commands are now partial,
  with the inventory still unaudited and the complete-support gate false.
- Added typed identifier bounds to find and aggregation source scans. Interval
  union, intersection and complement preserve open endpoints and BSON type
  brackets. Regex prefixes use byte boundaries, including the reference's
  non-ASCII optional-byte behavior; residual predicates still validate rows.
- Added sorted identifier branch cursors with independent continuation positions,
  prefetched record references and duplicate elimination before buffering.
  Durable record incarnation tokens distinguish updates from delete/reinsert,
  including identical replacement BSON. Legacy rows remain readable without a
  migration, and rollback, restart and namespace cleanup preserve the tokens.
  The pinned [merge executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/merge_sort.cpp)
  and [match normalization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/matcher/expression.cpp)
  explain the observed buffering and branch-order behavior.
- Preserved the original predicate's EOF eligibility before constant expression
  folding. Empty membership predicates and constant false expressions differ
  in initial cursor creation and whether sort validation is reached.
- New differential coverage includes typed bounds, regex prefixes, runtime errors,
  empty-result rewrites, pagination, projections, overlapping and permuted
  branches, updates, identical/different reinsertion, and identifiers beyond
  index-prefix and storage-key limits. Unsorted OR execution, residual branch
  filters, nested/common predicate rewrites and the full concurrency/resource
  audit remain pending. The compatibility inventory remains partial.
- Focused validation for this increment passes all 15,952 new range-plan cases
  against MongoDB 8.0.38. Full regression for `11a12c9e0` passes 115,990 reported
  Python checks and scenarios, all 117 native tests, formatting, Clippy and four
  Node driver scenarios. This includes the earlier 5,904 point-plan and 10,032
  hint cases. A broader
  360-case OR probe records 94 unresolved differences after normalizing
  unspecified unsorted row order. These remain follow-up work, including branch
  filter placement, nested OR flattening and candidate-plan trial buffering.
- Added sequential execution for compound identifier OR branches, with separate
  live positions and exact record-incarnation deduplication. Histories spill
  after an 8 MiB accounting threshold into sorted runs with logarithmic file
  compaction. Deleting and reinserting a document creates a distinct identity
  even after its earlier incarnation has spilled. Sorted branches continue to
  retain only buffered references.
- Nested identifier ORs now flatten with direct children before absorbed
  grandchildren, following the pinned
  [match optimizer](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/matcher/expression_tree.cpp).
  Duplicate and redundant conjunctions are absorbed within the tested Boolean
  simplifier limits. General Boolean rewriting and branch filter placement are
  still pending.
- Natural-order cases now check each engine's physical scan order and compare
  concurrent OR cursors with separately expressed natural-scan controls. The
  initial cross-engine assertions incorrectly required identical physical
  order. MongoDB's [natural-order contract](https://www.mongodb.com/docs/v8.0/reference/glossary/#std-term-natural-order)
  does not provide that guarantee. Explicit field sorts retain direct reference
  comparisons; natural pagination checks exact local document order and compares
  batch counts across engines.
- The updated 360-case OR audit retains 70 unresolved observations after
  separating 16 natural-mutation traces and 10 unspecified unsorted-order
  differences. Remaining cases concern branch/outer filters and common indexed
  predicates with candidate-plan trial buffering. These are failing audit
  observations, not passing coverage. All compatibility statuses remain partial.
- Focused validation passes 3,752 OR checks: 2,448 mutation cases, 1,296
  pagination cases and eight spill-history cases. Natural mutations use the
  per-engine controls described above. The existing 15,952 range comparisons,
  all 75 MongoDB native tests, formatting and Clippy also pass on this increment.
  Full regression for `ef07ce0bb` passes 119,742 reported Python checks and
  scenarios, all 120 native tests, formatting, Clippy and four Node driver
  scenarios. The executable hash stayed unchanged throughout that run.
- Branch-filter execution now distinguishes key predicates from fetched
  document predicates before OR deduplication. Fetched merge heads retain their
  original BSON in an 8 MiB encoded cache with reusable disk slots; key-filtered
  heads retain record references. Outer residuals stay above the branch scan.
  Branch ordering follows the pinned
  [index-tag ordering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/index_tag.cpp).
- Branch predicates now remain below the merge while outer predicates remain
  above it. A replacement can change `_id: 9` to `_id: 9.0` without changing
  its index key or incarnation. The old key may already have passed an integer
  type filter; fetching its updated document must not rerun that filter.
  Find projections still retain the original query for positional matching.
- Focused validation passes 7,640 branch checks: 6,336 filter/mutation cases,
  eight owned-row spill cases and 1,296 identifier-type replacement/update cases.
  All 123 native tests, formatting, Clippy and four Node driver scenarios pass.
  Equal `_id` sort keys from retained and recreated records are compared without
  tie order, preserving full BSON, batch counts and distinct-key order. The new
  cases are registered in the full suite; its completed full regression is
  recorded below. Earlier candidate validation also passed the existing 15,952
  range and 3,752 OR checks.
- Before cold trial execution, the 360-case OR audit had 48 unresolved observations after separating
  16 natural-mutation traces and two unspecified-order differences. A separate
  108-case key-filter audit has only six natural-mutation trace differences.
  Shared type predicates under an outer AND expose a further 194 differing
  traces: MongoDB hoists the common type predicate and evaluates competing
  plans. These remain failing audit evidence outside the passing suite count.
- Reference-only probes now cover 192 cardinality/cache cases, 288
  selectivity/skip/limit cases and eight work-budget/cache cases. Trial execution
  happens even for an empty initial batch. With 300 matching-source records,
  tested plans retain 101 results before later updates; smaller limits reduce
  this count. At the 10,000-work boundary, cached and hinted plans can retain
  different scan positions. These observations guide the remaining executor
  work; they do not establish implementation support. See the pinned
  [multi-plan executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/multi_plan.cpp),
  [trial limits](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/trial_period_utils.cpp)
  and [cached-plan executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/cached_plan.cpp).
- Identifier scans and OR branches now expose individual execution steps:
  a row, work without a row, or EOF. Scans over multiple intervals account for gap
  seeks; sorted merges fetch one missing head per step, and sequential branches
  expose transitions, rejected predicates and duplicate records. Existing
  cursor calls still consume steps until they produce a row or reach EOF.
- Pinned execution-stat fixtures cover 96 direct scans and 192 branch plans.
  They check total work, work without rows, returned identifiers and the exact
  work step producing each row. The fixture generator also runs limited
  explains to verify output positions. These checks establish the executor
  foundation; candidate enumeration, trial selection and plan-cache behavior
  were still pending at that checkpoint. That source passed 60 library tests, 20 MongoDB native
  integration tests and Clippy across all targets. The final candidate passes
  27,344 range, OR and branch-filter checks plus four Node driver scenarios.
  Full regression of this executor-step increment passed, as recorded below.
- Added a matrix for trial results covering find and aggregation,
  projections, runtime errors, sort direction, skip, limit and empty initial
  batches. Before cold trial execution, its 480 cases retained 154 failures
  (84 find, 70 aggregate), all with competing plans; all single-candidate controls
  matched. The subsequent passing result is recorded below. Reference probes show that find projections can fail during trial selection before an empty
  initial batch, while aggregation projections left after a source sort can
  defer the same failure until getMore. The shared source executor must preserve
  that distinction.
- The branch-filter increment `39f04be4e` passed its full regression: 127,382
  Python checks and scenarios, 123 native tests, formatting, Clippy and four
  Node driver scenarios. The executor-step increment `baa245917` also passed
  full regression: 127,382 Python checks, 125 native tests and four Node driver
  scenarios, plus formatting and Clippy. These results predate cold-trial code.
- Cold candidate trials now execute for a compound identifier OR beneath common
  identifier predicates in find and aggregation. They compare branch bounds
  against a common-bound scan, remove repeated common atoms before branch
  ordering, and retain the winner's projected results and continuation. Every
  candidate has independent cardinality state. Skip can precede FETCH when
  predicates permit it. Empty bounds collapse without extra branch transitions.
  Candidates complete each trial round before selection, with a 101-result
  ceiling reduced by the query limit and a collection-size work allowance.
- The 480 output-stage cases now pass, alongside 288 cold cardinality cases
  covering initial batch zero/one, sort direction, hints, skip, limits and the
  101-result boundary. Fresh reference fixtures verify both candidates' work,
  results, fetched documents, EOF, score and selection across 72 plans. These
  are focused results. Both matrices are now registered in the full integration
  suite after the earlier baseline completed.
- Native validation passes 62 library tests and 20 MongoDB integration tests,
  including a new test with projected nine-MiB rows that spill, survive record
  replacement and resume across response byte limits. All-target Clippy passes.
  Trial outputs use an eight-MiB encoded cache separate from branch-head caches;
  keys, decoded rows, temporary disk use, near-maximum BSON outputs and concurrent
  cursor budgets remain in the wider resource audit. Counting records for the
  work allowance currently walks index nodes; durable counts remain future work.
- The final candidate also passes the existing 27,344 range, OR and branch-filter
  checks and four Node driver scenarios. This focused run leaves the standard
  executable unchanged while the executor-step full regression continues.
- At this checkpoint, remaining trial work included general Boolean factoring, multiple OR choices,
  common key-filter placement, covered/blocking-sort candidates and the plan
  cache with inactive/active entries, replanning and invalidation. The broader
  lifetime audit initially found 96 differences in its second-OR query family;
  all 96 common-range cases and 288 limit/selectivity cases matched. These audit
  counts are separate from the passing integration count.
- Access planning now groups same-field equality and regex OR clauses into
  membership predicates. Numeric aliases coalesce, singleton memberships reduce
  to a predicate, and literal regex values under `$eq` remain distinct from regex
  matches. Nested groups retain direct-child/absorbed-child ordering. Original
  matcher queries remain available for output and positional projection behavior.
  The 192 saved lifetime cases now match, closing the 96 second-OR differences;
  these queries normalize to a common membership predicate rather than requiring
  arbitrary multiple-OR enumeration. A new 576-case find/aggregate matrix covers
  nested and duplicate membership forms, numeric widths, direction, pagination,
  hints, skip and limit. It passes against the pinned server and is registered in
  the integration suite. The full run passed 128,726 Python checks and scenarios,
  128 native tests and four Node driver scenarios, with formatting and Clippy.
  These results cover the membership-normalization commit; complete API support
  and the wider planner/cache audits remain open.
- Trial outputs now retain shared values through plan selection and aggregation
  source buffering. A bounded eight-MiB encoded cache spills complete value graphs
  to an anonymous file. Each shared node is encoded once, including its cursor
  budget and cached-field state. The graph test round-trips a logically huge
  repeated payload without expanding it and verifies cache accounting, exact BSON
  values and memory release. Final BSON-size checks occur on cursor emission.
- The original 16 near-limit output probes now match, including valid results
  above the stored-document limit and errors deferred until getMore after an
  empty first batch. Expanded probes also exposed ordinary find projection error
  precedence: a later expression error must precede final BSON serialization.
  Find now uses the same shared evaluator for ordinary and trial execution,
  including slice, element-match and positional projections. All 304 new cases
  pass: 112 size, intermediate-shrinking and error-order cases plus 192 projection
  cases with cursor mutations. Another 12 source-batch byte-boundary probes match
  across repeated values and root aliases. Existing projection/expression checks
  pass 23,310 comparisons, positional projections pass 2,262, and all four Node
  driver scenarios pass. Native validation passes 64 library tests, 20 MongoDB
  integration tests and all-target Clippy. The new 304 cases are now registered
  in integration after the earlier full run passed. The expanded full regression
  passed 129,030 Python checks and scenarios, 129 native tests and four Node
  driver scenarios, with formatting and Clippy. These counts do not imply complete API support.
- The earlier eight-case work-budget audit finished with eight raw differences.
  Six used different input BSON field order between engines. A corrected rerun
  passes all six cold/hinted cases. Two warm unhinted cases exposed real plan-cache
  gaps. The cache implementation now passes all eight corrected work-budget cases,
  closing both warm-case differences. The original report remains development
  evidence, not passing coverage.
- Unhinted identifier trials now share inactive and active cache entries across
  find and aggregation. Inactive work thresholds grow until a new trial can
  promote the entry. Active plans receive ten times their recorded work budget;
  failure discards their trial results before fresh candidate selection. Bounds,
  filters and output stages come from the current request. Cache entries retain
  the access-path choice and work allowance, with 5,000 entries per collection
  and least-recently-used eviction.
- Cache keys include parameterized predicates, projection dependencies, identifier
  sort direction and strict API mode. Native tests compare 58 query shapes and
  14 projection dependency cases with independent reference results. They cover
  nested membership and negation, regex flag sets, special comparison operands
  and parameter reordering. Skip and limit share an entry. General Boolean and
  expression rewrites, indexability discriminators, aggregation dependency
  rewrites and cache API commands still need implementation or audit.
- Cache invalidation follows committed catalog changes. Same-database rename
  preserves the source entries and removes the replaced target; cross-database
  rename, collection drop and database drop clear affected entries. Native tests
  verify aborted catalog changes preserve entries, inactive promotion follows
  reference work counts, and failed cached trials discard their owned rows.
  Final native validation passes 72 library tests, 20 integration tests, formatting
  and all-target Clippy; all four Node driver scenarios pass. The 384 new warm-query
  comparisons pass, as do all 488 saved lifetime, limit/selectivity and work-budget cases.
  The new matrix is registered after the preceding full regression passed. The
  expanded full suite contains 129,414 Python checks and scenarios, 137 native
  tests and four Node driver scenarios; its cache-enabled run passed.
- The initial cursor audit found 120 API-parameter differences across find,
  aggregation and both catalog cursors. Cursors now retain `apiVersion` and the
  optional strict/deprecation flags. getMore compares their presence and values
  after request and namespace validation. A mismatch returns `APIMismatchError`
  with the reference parameter rendering and preserves the cursor for retry.
  The check precedes batch execution, including deferred collection-generation
  checks. Empty collection names now fail with `InvalidNamespace` before lookup.
- New differential coverage passes 888 cases: 800 combinations of all ten valid
  API configurations over eight cursor paths, 40 validation-precedence cases and
  48 collection-lifecycle cases. These verify ordinary, sorted, candidate-trial
  and catalog cursors, cross-connection retries, exact mismatch messages and
  behavior after drop, rename, rename-back, recreation and database drop.
  Independent wire connections keep the API audit separate from implicit session
  ownership. The earlier two-PyMongo-client fixture hit reference session errors
  and was corrected before counting comparisons. Validation also passes 72 library
  tests, 20 native integration tests, formatting, all-target Clippy and four Node
  driver scenarios. The new modules await registration
  until the preceding cache-enabled full regression completes.
- `planCacheClear` now removes all collection entries or matching implemented
  query, projection-dependency and sort shapes. It ignores the strict API flag
  when selecting entries and removes inactive entries too. Cache changes run
  under the storage gate without document writes or cursor invalidation.
  Missing collections succeed before shape parsing. Request validation covers
  object/array shape inputs, namespace names and symbols, local concerns,
  zero/invalid time limits, binary collation options, Stable API restrictions
  and help requests. Ordinary unknown command fields are ignored; unimplemented
  session and transaction controls remain rejected.
- Independent cache inspection on MongoDB 8.0.38 checks 15 clear operations over
  18 active entries per collection. Selective clears remove both strict API
  modes and preserve other sort/projection groups. Both `$natural` directions
  clear the unsorted shape; a nonidentifier sort preserves those entries. Help
  preserves all entries. Native tests cover these groups with active and inactive
  entries and exercise actual warmed commands, rejected clears, other namespaces
  and unchanged storage commit positions. The new command passes 641 request
  comparisons, 24 raw BSON comparisons, 74 library tests, 20 native integration
  tests, formatting, all-target Clippy and all four Node driver scenarios.
  All 240 cursor-lifetime comparisons pass on the final candidate, for 905 new
  command/raw-BSON/lifetime comparisons. The shared catalog lookup and concern
  helpers also pass all 1,662 existing index-catalog comparisons. Registration of
  the new modules awaits the preceding full regression.
- The initial command matrix exposed existing unsupported `$add` and `$divide`
  expressions; they remain pending in the expression inventory. The focused
  validation matrix uses implemented expressions for optimizer error precedence.
  Remaining command gaps include nonbinary collation, positive deadlines,
  full generic/namespace validation, broader canonical keys, secondary plans,
  sessions, authorization and distributed behavior. The command inventory typo
  `NextplanCacheClear` is corrected to `planCacheClear`; its status is partial.
- The cache-enabled full regression passed 129,414 Python checks and scenarios,
  137 native tests and four Node driver scenarios. The 888 cursor API cases and
  905 cache-clear cases are now registered, bringing the next full Python run
  to 131,207 checks and scenarios.
- Secondary index definitions now have a versioned durable representation with
  independent storage identities and resumable build positions. Legacy collection
  records retain their encoding when no secondary definitions are present. Native
  tests verify identity, UUID and progress round trips and reject malformed or
  conflicting entries. Specification normalization matches 192 reference results,
  including BSON type and field order, numeric directions, legacy option coercion
  and binary collation. Shared collation validation preserves cache-clear behavior.
  Validation passes 77 library tests and all-target Clippy. This is an internal
  foundation: createIndexes/dropIndexes, secondary key storage, maintenance and
  query access remain pending.
- Ordered secondary key generation now matches 648 reference key counts and
  5,372 unique-index collision results. It handles compound direction, numeric
  equivalence, sparse omissions, shared array paths, nested empty arrays and
  parallel-array errors. Numeric path components through arrays remain explicitly
  unsupported. Multikey path metadata, additional index families and resource
  limits still need implementation or audit before broader query integration.
- Secondary entries use the durable balanced tree with an 8 KiB key prefix, a
  compact document locator and a key ordinal. Long comparisons regenerate the
  key from the document. Locators preserve legacy cursor incarnations and are
  maintained with inserts, replacements, modifier updates, upserts and deletes.
  Unique checks and every affected index share the document transaction.
  Collection and database cleanup now reclaim secondary trees and locators;
  ready secondary definitions are included in catalog snapshots.
- New native tests verify rollback after unique and parallel-array errors,
  competing unique writes, forward/reverse pagination, restart, rename and drop
  cleanup. They cover compound encodings larger than 32 MiB and 63 indexes over
  a 900 KiB primary key, with secondary entries below 100 bytes in that case.
  Validation passes 83 library tests, 20 MongoDB integration tests, 45 storage
  engine tests, formatting and all-target Clippy. Public create/drop commands,
  build recovery and secondary query access remain pending.
- The expanded full regression on the preceding catalog foundation stopped on
  a five-second client timeout in an existing 16 MiB array-update test. All 11
  large-array checks passed separately on the unchanged binary with the original
  timeout. The full 131,207-check run needs a successful completion; the earlier
  129,414-check full result remains verified.
- `createIndexes` now builds ordinary ordered indexes on empty and populated
  collections. It validates requested definitions as a group, handles repeated
  indexes and name/key/option conflicts, enforces the 64-index and 32-field limits and reports
  reference counts. New indexes on empty collections become ready atomically;
  populated collections commit bounded row batches and durable shared progress.
  Startup resumes pending groups. A failed group queues all its trees for cleanup
  and preserves existing indexes and documents.
- Unique indexes accept temporary duplicates during construction and validate
  the whole group before publishing readiness. Native tests follow independent
  paused-reference observations for duplicate insertion/removal, duplicate
  updates and repair, and immediate parallel-array write errors. Tests verify
  rollback of keys with build progress, writes between batches, reopening,
  failed-build recovery and cleanup. Ordinary standalone catalog cursors include
  pending definitions; their optional build flags match the observed standalone
  shapes. Rename rejects active builds on source or target. Collection/database
  drop aborts the affected group without touching a recreated collection.
- The new command passes 466 Python comparisons: 146 request cases, 77 conflict
  and count cases, 30 atomicity scenarios, 208 driver/write observations and five
  index-limit checks. Catalog specifications are compared as BSON, preserving
  type and field order. All 87 library tests, 20 native integration tests,
  formatting and all-target Clippy pass. The four existing Node driver scenarios
  and a new index-creation/uniqueness/catalog/drop workflow pass. New test modules
  await registration until the preceding full run ends. The 1,662 existing
  catalog comparisons also pass on this implementation.
- `drop` now reports the actual number of indexes, including pending builds.
  Secondary query plans, hints, full build-resource budgets, additional index
  families/options and the remaining command/namespace/error audits are still
  required. The command status is partial; this does not close full API support.
- Repeated full-run client timeouts moved across maximum-size array operations
  and bulk arithmetic inserts under shared debug-build load. All 15 focused
  array boundary checks pass; measured commands on a fresh database took up to
  2.384 seconds. The conformance client now uses a finite 30-second default,
  preserving explicit overrides and all semantic assertions. The current full
  run still targets the preceding storage implementation and 131,207 Python
  checks; the new createIndexes comparisons have not been added to that run.
- `dropIndexes` now accepts names, key patterns and arrays of names, protects
  `_id_`, rejects ambiguous patterns and removes ready indexes atomically.
  Duplicate/missing names leave the requested indexes intact. Successful removal
  queues durable tree cleanup and invalidates the collection's plan cache.
- Build cancellation matches the reference's whole-group rule. A subset or
  superset of a pending group's names cannot cancel it. `"*"` cancels all groups;
  the array form retains the reference's distinct behavior after cancellation.
  Cancellation remains committed when a subsequent removal fails, including an
  `_id_` error or another independently active build. Startup and cleanup tests
  verify that recreated index names keep their new trees and uniqueness rules.
  Create replies now report the index count observed when their build finishes.
- The removal command passes 160 request/catalog comparisons and 11 write-rule
  comparisons against MongoDB 8.0.38. Controlled reference runs cover 13 pending
  group scenarios and independently active builds. Three new native tests cover
  rollback, cancellation, restart and cleanup; the 89-test library suite and the
  subsequent seven-test index lifecycle run pass (90 library tests in total).
  All 20 native integration tests, 466 creation and 1,662 catalog regressions,
  all six Node scenarios, formatting and all-target Clippy pass. Registration
  of these test modules still awaits
  completion of the preceding full run. Both index commands remain partial.
- Secondary trees now persist the path components that have encountered arrays.
  Key generation matches 180 independent reference `explain` observations,
  including nested/shared arrays, sparse paths with no stored key and rejected
  parallel arrays. Metadata changes share the key transaction, survive deletion
  and restart, and are reclaimed when the index is dropped. Recreating an index
  starts new history. Older trees without metadata retain an explicit unknown
  state; their past array history cannot be reconstructed from surviving rows.
- The three new library tests and all 90 prior tests pass, along with 20 native
  integration tests, all 637 create/drop reference comparisons, formatting and all-target
  Clippy. Existing index entries and root formats remain readable.
- Explicit secondary hints in `find` now resolve ordinary ready indexes by name
  or key pattern. Hidden indexes are excluded; ambiguous patterns return error
  27. The cursor scans the selected tree, applies the query and projection, and
  retains its index identity so dropping/recreating that name kills the old
  cursor. Unrelated index removal leaves it usable, including buffered sorts.
- Multikey scans use the deduplication decision made during planning and an
  exact record-incarnation set with bounded memory and spill storage. Scalar
  scans retain the reference's ability to return moved records again. Compatible
  index prefixes supply sort order; bounds on overlapping multikey paths require
  a blocking sort. Large-result batching preserves already projected rows across
  subsequent updates. Legacy indexes with unknown array history use conservative
  deduplication and blocking sorts.
- New differential coverage passes 1,826 comparisons: 1,200 hint/shape cases,
  30 cursor lifetimes, 12 mutation cases, 576 pagination/limit cases and eight
  large-document/resource scenarios. Native coverage includes query restart and
  index replacement, bringing the library total to 94, plus 20 integration tests.
  All 10,032 prior hint comparisons, seven Node scenarios, formatting and
  all-target Clippy pass on the final candidate.
  The new scans currently visit the full selected index; secondary range bounds,
  compound bound combination, covered plans, full sort/error timing audits and
  automatic selection remain incomplete. Other command families still need
  secondary access integration. The compatibility inventory remains partial.
- The full regression on secondary-storage source `ea2e6bd32` passed all
  131,207 Python checks and four Node scenarios. Its result and binary hash were
  archived before registering the 466 creation, 171 removal and 1,826 secondary
  cursor comparisons. The expanded run targets 133,670 Python checks and seven
  Node scenarios. Registration does not imply that this expanded run has passed.
- Explicit secondary scans now seek normalized leading-field intervals instead
  of visiting the whole selected tree. Inclusive/exclusive endpoints account for
  compound suffixes and the record incarnation; descending indexes reverse both
  endpoints and bytes. Continuations retain the chosen bounds across writes.
  Multikey records are encountered at their first qualifying key and retain
  the deduplication decision made when the cursor opened.
- Scalar conjunctions and same-element value predicates can intersect bounds.
  Independent array predicates retain a full range until competing plan selection
  is implemented. Null exclusions on multikey dotted paths remain fetch predicates
  where excluding null keys would lose array documents. Array equality, typed
  ranges, membership, negation, regex prefixes and MinKey/MaxKey cases use the
  tested reference intervals. Sort eligibility uses those same bounds; scalar
  equality fields do not reverse the remaining keys or record tie order.
- All 18,094 new reference comparisons pass on the final range candidate: 17,352
  typed/projection/batch cases, 54 array scan-order cases, 240 nested-path cases,
  320 sorted range/limit cases, 96 concurrent mutation cases and 32 long-key cases.
  Array sort comparisons include a unique tie breaker where values repeat,
  following the documented [sort consistency contract](https://www.mongodb.com/docs/v8.0/reference/method/cursor.sort/#sort-consistency).
  Separate fixtures with distinct sort keys check index-provided ordering and
  cursor EOF timing. All 1,826 existing secondary cursor comparisons, 10,032 hint
  checks, seven Node scenarios, 95 library tests, 20 native integration tests,
  formatting and all-target Clippy pass.
- The expanded full run on source `cbbc7f0cf` remains in progress at this checkpoint.
  Its 598 Rust tests and documentation tests passed before Python execution.
  The new range modules await registration to keep that run's imported inputs
  stable. The prepared next run targets 151,764 Python checks. The inventory
  remains 18 partial and 142 pending commands; full compatibility is incomplete.
- Explicit secondary scans now check every compound component before fetching
  and deduplicating records. Equality prefixes produce direct tree ranges;
  interval-count and byte limits fall back to exact component checks over the
  leading range. A nonallocating parser finds BSON component boundaries in
  ascending and descending keys, including escaped strings and nested values.
- Object `$elemMatch` bounds retain their expression identity and innermost
  relative path, matching the pinned reference enumerator. Separate clauses do
  not identify the same array element. Shared array paths combine bounds only
  when that scope permits it; independent competing predicates remain pending.
- Eligible scalar suffix sorts skip point prefixes or merge exploded point-union
  scans. Expansion follows the reference's 200-scan limit and remaining-suffix
  multikey restriction. Heads retain their original key and record incarnation;
  removing that key discards the head, while unindexed changes remain visible
  during fetch. Multikey deduplication occurs when a head is buffered and survives
  its invalidation. The shared extra scan-bound budget is 8 MiB. Retained head and
  continuation keys still need a shared byte budget; full resource support is
  not claimed.
- The final compound candidate passes 97 library tests, 20 native integration
  tests, formatting and all-target Clippy. Native coverage verifies reopened
  compound scopes and invalidated multikey merge heads. The 1,826 existing
  secondary cursor comparisons, 10,032 hint comparisons and seven Node scenarios
  also pass, along with all 18,094 prior range comparisons.
- All 4,106 new compound comparisons pass against MongoDB 8.0.38: 720 range cases,
  50 object scopes, 1,280 sorted/pagination cases, 32 cursor mutations, 56 merge
  lifetimes, 1,880 typed-key cases, 40 expansion-boundary cases, 32 long-key cases
  and 16 mixed-BSON merge-sort cases. The long-key fixtures exercise fallback
  beyond the concatenated-bound budget. These checks do not close the retained
  key memory gap described above.
- The broader 133,670-check run on source `cbbc7f0cf` is still active without a
  reported failure. Its binary and imported test inputs remain unchanged. The
  guarded registration prepared for the next run includes range and compound
  suites, bringing that run's target to 155,870 Python checks and seven Node
  scenarios. The inventory remains 18 partial and 142 pending commands.
- Retained secondary merge keys and physical record references now share an
  8 MiB byte cache. Excess bytes use one anonymous file per cursor. Each slot's
  capacity grows geometrically and is reused; disk growth depends on peak slot
  sizes rather than the number of rows consumed. Spilled sort spans compare in
  8 KiB chunks, and exhausting all branches closes the file. Cursor destruction
  also releases it. A branch resume or fetch can temporarily materialize one
  full key and record reference; this change does not claim a total process
  memory bound or complete the transient-encoding and spill-failure audit.
- The preceding full regression on source `cbbc7f0cf` completed successfully:
  133,670 Python checks, seven Node scenarios and 598 Rust/documentation tests.
  Its report, source commit and binary digest were verified and archived before
  registering range, compound and merge-storage suites. The next full run's
  target is 155,878 Python checks and seven Node scenarios.
- All 100 library tests pass, including new byte-cache growth/reuse checks,
  truncated spill errors and forced-spill cursor mutations after restart.
  All-target Clippy, formatting and 20 native integration tests pass. Eight new
  driver comparisons cover independent and combined key/record memory pressure,
  indexed moves, late fetches, replacements, cancellation, index removal and
  encoded compound keys larger than 16 MiB. The latter come from valid 5 MiB
  documents with overlapping indexed paths. The existing 1,826 secondary cursor
  comparisons, all 4,106 compound regressions (including the long-key suite),
  and seven Node scenarios also pass.
- Seventy-two pinned-reference observations confirm data-dependent selection
  between independent array predicates, including explicit hints. Reversing the
  predicate's document order does not select a fixed bound. These observations
  guide the next candidate-enumeration/trial work; they are not conformance
  checks and do not close that gap.
- Secondary merge branches now use explicit index work steps, including gap
  seeks, duplicate elimination and EOF. An independent lexicographic interval
  checker handles mixed index directions and reverse scans without expanding
  the Cartesian product. Its 288 checked-in traces match MongoDB 8.0.38 for
  output order, the work step producing each row, total works, examined keys,
  seeks and duplicate counts. The fixture generator retains the full reference
  explains for review. This supplies a stepping primitive for candidate trials;
  it does not yet implement candidate enumeration or selection.
- Corrected hinted fallback scans: an absent or unindexable leading predicate
  leaves every index component unrestricted, with trailing predicates applied
  after fetching documents. A usable leading predicate with unrestricted bounds
  still retains its array scope, allowing valid compounding with trailing fields.
  All 2,128 new driver comparisons pass, including mixed directions, blocking
  and index sorts, limits, initial empty batches and same-element scope cases.
- All 101 library tests and 20 native integration tests pass, with formatting
  and all-target Clippy. The range and hint regressions pass 18,094 and 10,032
  checks respectively; all 4,106 compound, 1,826 secondary cursor and eight
  merge-resource checks pass, as do seven Node driver scenarios. The current full run remains tied
  to source `6a6bedbe0`; its inputs and executable stay frozen. New fallback
  tests have a guarded registration prepared for the next full run, whose
  target will be 158,006 Python checks after adding these 2,128 cases.
- Added single-index predicate assignment for conjunctions. The enumerator
  preserves innermost array-element identities, groups compatible leading
  predicates, then assigns trailing predicates in canonical order while tracking
  shared array prefixes. Single-plan queries now use these assignments, fixing
  trailing array bounds that previously fell back to an unrestricted scan.
  Scope grouping uses a map and expression sorting caches path keys. Equivalent
  comparison, membership, existence and type predicates in the same scope
  coalesce; other canonicalization and predicate-tightness audits remain open.
- The assignment fixture matches 707 MongoDB 8.0.38 reference cases, including
  nested object and value arrays, separate element scopes, duplicate comparisons,
  mixed index directions and both input orders at the 64-plan cutoff. The cutoff
  follows the pinned server's
  [indexed-solution limit](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/query_knobs.idl).
  These fixtures exercise the single-index family. Intersection execution and
  the ordering and ranking of runtime trial candidates remain unverified.
- All 4,204 new driver cases pass: 4,140 sorted/unsorted cursor, limit and batch
  comparisons, plus 64 between-batch mutations involving indexed moves,
  delete/reinsert, payload changes and new records. The nested mutation cases
  combine a scalar leading field with shared and deeper array paths. All 102
  library tests, 20 native integration tests, formatting and all-target Clippy
  pass. The 2,128 fallback comparisons and seven Node scenarios also pass.
  Final-candidate regressions additionally pass 18,094 range, 10,032 hint,
  4,106 compound, 1,826 secondary cursor and eight merge-resource checks,
  bringing the focused Python total to 40,398.
- The full regression on source `6a6bedbe0` remains active with frozen inputs.
  Guarded registration for the fallback and assignment suites is prepared; it
  adds 6,332 cases and raises the next full run's target to 162,210 Python checks.
  Multiple leading assignments, runtime trials, assigned key/FETCH filters,
  intersections, general OR, automatic and covered plans remain incomplete.
- Forty-eight new pinned-reference lifetime observations distinguish single
  scans from competing plans. Secondary trials run even with an initial
  `batchSize: 0`, retaining projected rows across later updates and deletions;
  a single scan defers reads and sees those mutations. The trial executor must
  prepare during cursor creation and own its buffered results. These observations
  guide the next implementation and are not differential conformance checks.
- Added cold secondary trials for eligible nonblocking FETCH/IXSCAN families.
  Candidates complete each round, then rank by productivity, EOF, documents
  examined and index-bound prefixes. Bound ranking retains assigned predicate
  operands to distinguish BSON endpoint types; ambiguous endpoint provenance
  keeps the existing scan path. Key-filter, intersection, blocking-sort, merge,
  general Boolean and automatic/covered candidate families remain open.
  Trial preparation precedes even an empty first batch. Projected rows share an
  8 MiB cache and spill to an anonymous file; continuation keys use a separate
  shared 8 MiB slot store. The winner resumes live index reads after draining
  its owned rows, retaining planning-time deduplication and record incarnations.
- New native fixtures check 254 complete candidate families against the pinned
  reference: work, advances, EOF, fetches, examined keys, seeks, duplicate drops
  and winner scores. Canonical comparison now includes sorted child shapes.
  Fully tied object-scope candidates can swap order between reference runs:
  the pinned [enumerator](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/plan_enumerator/plan_enumerator.cpp)
  groups those scopes by expression address. The fixture therefore requires a
  top-ranked winner rather than reproducing process-specific pointer order.
  Ranking follows the pinned [ranker](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/plan_ranker.cpp)
  and [tie-breakers](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/plan_ranker_util.h).
- Final trial-candidate validation passes 44,674 focused Python comparisons:
  4,276 new trial cases plus all 40,398 checks from the previous assignment
  increment. The new cases cover ordering and pagination, BSON operand types,
  owned rows across updates and deletion, live continuation after the 101-row
  trial budget, nonblocking index sorts, spill/response boundaries and projection
  error timing. All 103 library tests, 20 native integration tests, seven Node
  scenarios, formatting, all-target Clippy and inventory validation pass.
- The protected full run on `6a6bedbe0` finished successfully: 155,878 Python
  checks, seven Node scenarios and 604 Rust tests/doctests, plus formatting,
  Clippy and inventory validation. Its result and binary/source hashes are
  archived. The next full run registers fallback, assignment and trial suites
  for a target of 166,486 Python comparisons and seven Node scenarios.
- Extended cold multikey FETCH/IXSCAN trials to regex, modulo, type, null, array
  and negated predicates. Regex and modulo predicate identities now coalesce
  duplicates. Value `$elemMatch` contributes index bounds only when every child
  can use the index; bits and negated regex/modulo/type children keep the entire
  element predicate on FETCH. Scalar key-filter execution remains pending.
- Compound seeks now turn incomplete type prefixes into concrete BSON endpoints
  before appending the next field. This fixes skipped boolean false and numeric
  NaN keys and retains correct work counts with restricted trailing fields.
  The boundary matrix includes finite type extrema and raw undefined, symbol
  and DBPointer values in both index directions.
- Each trial assignment retains selected predicate locations and constructs its
  own ordered FETCH filter. This follows the pinned server's
  [index-tag ordering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/index_tag.cpp),
  including propagation through object `$elemMatch`. Inexact covered predicates
  on an overall multikey index remain on FETCH, as in the pinned
  [access planner](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/planner_access.cpp).
  Exact predicates can still be rechecked safely; projection retains the original
  query. Computed predicates, general Boolean trees and scalar key-filter stages
  require additional planning support.
- The new reference capture contains 1,032 candidate families from 1,056 explains.
  Fixtures verify works, advances, EOF, fetches, keys, seeks, duplicates and winner
  scores. Driver matrices add 8,448 predicate comparisons, 5,440 BSON boundary
  comparisons and 2,432 regex error-order comparisons. All 16,320 new comparisons
  pass on the final candidate. The previous 44,674 focused comparisons also pass,
  bringing this increment's focused total to 60,994. All 104 library tests,
  20 native integration tests, seven Node scenarios, formatting, all-target Clippy
  and inventory validation pass. Source, executable, fixture and log hashes are
  archived. This is focused verification, not a full-suite result.
- Boundary setup exposed an additional insert gap: the reference generates a new
  timestamp for each top-level zero timestamp other than `_id`, while preserving
  nested zero timestamps. Mako preserved all of them at that checkpoint; the
  subsequent write increment below closes that gap. The seek tests establish literal zero with
  a modifier update before creating the index, separating stored-value setup from
  index-bound behavior.
- The full run on `3d18fbccd` remains protected with frozen runtime inputs and
  executable. Registration of the 16,320 new driver comparisons is prepared
  outside those files and guarded on that run's verified success. The next full
  target is 182,806 Python checks; that expanded full run has not started.
- Current next work: extend secondary trials to remaining key/FETCH predicates,
  intersections, sort/merge candidates and general compound OR plans,
  then automatic query plans,
  then connect aggregate/count/distinct access. Continue the remaining build and option audits. Continue remaining
  candidate/cache semantics, grouping and the remaining expressions and stages. Keep source cache layouts, deprecated
  BSON memory accounting, source
  plan rewrites and metadata sorts in the conformance audit. Continue the
  protected namespace, command-option, BSON and deprecated-wire-type audits.
  Extend differential cases alongside each change.
- Inserts now prepare top-level zero timestamps before storage execution, sharing
  the local clock with `$currentDate`. `_id`, nested timestamps and nonzero
  timestamps remain literal. Preparation validates size, storage depth and `_id`
  before consuming ticks. The default execution groups contain up to 500 documents
  or 256 KiB; invalid input flushes the preceding group, and duplicate-key errors
  retain all ticks consumed while preparing that group. This follows the pinned
  [insert preparation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/ops/insert.cpp)
  and [batch execution](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/ops/write_ops_exec.cpp)
  semantics, verified with driver probes at both group boundaries.
- Replacement updates generate these timestamps once after update parsing and
  before query parsing, matching the pinned
  [replacement executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/update/object_replace_executor.cpp).
  No-match replacements, query errors and execution failures retain the consumed
  ticks. Modifier and pipeline upserts preserve zero timestamps. Inserts and
  updates accept boolean `bypassEmptyTsReplacement`; strict Stable API mode
  rejects the option before checking its type.
- Update statements now share one command-level expression context. A later
  statement's `$$CLUSTER_TIME` retains the original snapshot even when an earlier
  replacement or `$currentDate` consumes newer ticks. The preparation clock
  remains local; replication and distributed clock behavior are still pending.
- Timestamp validation passes 526 new Python checks, 9,308 existing update checks
  and 5,440 secondary BSON-boundary checks: 15,274 distinct focused checks in total.
  All 105 library tests, 20 native integration tests, seven Node scenarios,
  formatting and all-target Clippy pass. The new tests check BSON field order,
  clock consumption, invalid IDs, duplicate keys, ordered/unordered execution,
  replacement no-matches, upserts, bypass options, shared snapshots, concurrent
  connections and indexed generated values. An additional 38 boundary executions
  repeated cases already included in the update total and are not double-counted.
- The protected full regression on `3d18fbccd` completed and its frozen inputs
  passed hash verification: 166,486 Python checks, 607 Rust tests/doctests and
  seven Node scenarios, plus formatting, Clippy and inventory validation. Its
  report, source and executable hashes are archived. The following increment
  registers the prepared predicate and timestamp checks alongside its size cases.
- Follow-up BSON probes confirm two remaining boundaries: the wire decoder's
  depth cap is 128 while the reference defaults to 200, with a storage limit of
  180 nonempty levels; and the reference accepts an input document up to 16 MiB
  before adding a missing `_id`, even if the stored result grows by 17 bytes.
  The size increment below closes the generated-identifier allowance gap.
  Wire nesting remains an explicit inventory gap; the preparation depth check
  alone does not close wire nesting conformance. Continue these BSON audits and the secondary planning
  work above before advancing the remaining command and deployment stages.

- Insert preparation now retains whether it generated `_id`. Storage accepts
  those validated records up to 16 MiB plus 17 bytes without relaxing the limit
  for caller-supplied identifiers or upserts. Read guards, sort runs and merge
  spill slots retain the full accepted record.
- Updates of enlarged records match the pinned server's no-op and in-place
  behavior. Fixed-width field changes can succeed; structural array changes,
  replacements and pipeline changes must fit the ordinary final-size limit.
  Oversized upserts return 17420. Existing-document failures distinguish the
  simple literal `_id` express path (10334) from ordinary updates (17419), as in
  the pinned [express executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/express/express_plan.h)
  and [update stage](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/update_stage.cpp).
  Omitting `_id` in an otherwise unchanged nonempty replacement counts as a
  write, matching the replacement executor's BSON comparison before retaining
  the old identifier.
- Size validation passes 260 new differential checks: 32 insert boundaries,
  219 update/upsert cases and nine read/cursor scenarios, including indexed and
  disk-backed sorted reads of 16 MiB plus 17-byte records. The final executable
  also passes 9,308 existing update checks and 526 timestamp checks: 10,094
  focused Python comparisons in total. All 107 library tests, formatting,
  all-target Clippy and inventory validation pass. New native checks cover
  rollback, reopen and nonoverlapping merge spill slots.
- Registration now includes the earlier 16,320 predicate checks, 526 timestamp
  checks and 260 size checks. The next full target is 183,592 Python checks,
  611 Rust tests/doctests and seven Node scenarios. Completion of that full run
  must be verified separately; focused checks do not establish full support.
- Wire validation now accepts the default 200 nesting levels, including empty
  containers and the two levels contributed by JavaScript code with scope.
  Body documents and document-sequence entries validate independently before
  assembly, preserving their different envelope depths. Exceeding the wire
  limit rejects the whole command before any write, while an accepted wire
  document can still receive a per-document storage-depth error.
- Deep BSON returns OP_MSG error 15 (`Overflow`), or legacy-handshake error 22
  (`InvalidBSON`), and leaves the connection usable. Unacknowledged requests
  suppress the error reply and permit the following request. Validation stops
  at the bounded depth before allocating an owned recursive BSON tree. The
  pinned [BSON validator](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/bson/bson_validate.cpp)
  and raw-socket probes establish these boundaries. Identifier validation and
  equality-key encoding still have a separate 128-level guard; that remaining
  BSON gap is tracked explicitly for the next increment.
- Nesting validation passes 343 new raw-wire/reference comparisons and 100
  existing protocol, document and identifier cases. All 107 library tests,
  21 native integration tests, seven Node scenarios, formatting and all-target
  Clippy pass. The native boundary test accepts depth 200 on the fixed worker
  stack and rejects depth 2,000 before owned decoding.
- The full size run on `978424910` remains active with 73 frozen test inputs
  and executable. Its 611 Rust tests/doctests, formatting, Clippy and build
  have passed; its Python/Node phase still needs completion. Registration
  of the 343 wire-depth checks is prepared outside its frozen files and guarded
  on verified completion. That next full target is 183,935 Python checks,
  612 Rust tests/doctests and seven Node scenarios.
- Identifier validation and canonical equality keys now accept values beyond
  the old 128-level guard, up to the wire boundary. Nested Int32/Int64 aliases
  retain numeric equality. Primary index scans separately enforce the enclosing
  BSON level added during key reconstruction, including two levels per
  JavaScript scope. The check runs when visiting a selected index entry and
  leaves writes and direct equality-key lookup usable at the boundary. Scalar
  keys avoid an unnecessary traversal of their encoded payload.
- Reference probes found a pinned-server defect: inserting an exact duplicate
  of a 100-scope scalar identifier through an OP_MSG sequence terminates MongoDB
  8.0.38 while it decodes the key to construct its duplicate error. Its fatal
  log reports KeyString nesting Overflow. Mako deliberately returns DuplicateKey
  and preserves the record. The driver matrix skips only that fatal reference
  operation and checks Mako's result separately; the known defect is recorded
  in the inventory. Ordinary duplicate comparisons still run on both servers.
- The [reference key decoder](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/storage/key_string.cpp)
  and raw probes establish the recoverable primary index overflow. Secondary
  index reconstruction at this boundary, remaining query/update depth limits
  and parser/error-order audits remain open.
- Identifier-depth validation passes 112 new scenarios, 681 existing identifier
  index comparisons, 5,904 point-plan comparisons and 100 protocol/document/BSON
  checks: 6,797 focused Python checks. All 108 library tests, 21 native integration
  tests, seven Node scenarios, formatting, all-target Clippy and inventory
  validation pass. The new native test reopens deep object, nested-array and
  scoped-code identifiers, verifies numeric aliases and duplicate handling, and
  checks the distinction between physical reads and primary index overflow.
- The full size run remains protected on `978424910`. Combined registration of
  343 wire-depth and 112 identifier-depth scenarios is prepared outside its
  frozen inputs and guarded on verified success. The subsequent full target is
  184,047 Python checks, 613 Rust tests/doctests and seven Node scenarios; it has
  not started. The current focused evidence does not replace that full result.
- Secondary index reads now validate BSON reconstruction depth for every
  compound component, respecting descending encoding. A final scalar component
  avoids traversing its payload. Unique index build validation continues to
  compare encoded keys without imposing a read-side depth restriction. The new
  native check builds four unique index patterns, reopens the database, checks
  forward/reverse overflow replies and verifies removal, reinsertion and rollback.
- Cursor probes exposed a separate error-timing gap in the older direct range
  visitor: it skipped a deep key between disjoint membership intervals, while
  MongoDB visits and decodes that key before the bounds checker advances. Ordinary
  secondary cursors and blocking sorts now use the existing entry/seek executor
  shared by trials and merge branches. The unused direct visitor and its residual
  component checker are removed. Continuations use a bounded slot cache, and
  fetched records retain their incarnation and index-membership checks.
- Reference behavior follows the pinned
  [index scan](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/index_scan.cpp):
  storage end positions can exclude keys before decoding, while compound bounds
  checks and document filters happen afterward. New matrices compare build order,
  uniqueness, empty containers, scopes nested inside objects, forward/reverse
  patterns, empty first batches, getMore failure disposal, disjoint intervals,
  sorting and limits.
- An aggregation probe reconfirmed the existing gap in secondary index hints:
  Mako rejects the hint before opening a cursor, while the reference can return
  rows and later encounter depth overflow. That probe is retained separately;
  secondary hints for aggregation remain pending and are not counted in the
  passing find matrices.
- Secondary-depth validation passes 552 new scenarios and 26,162 existing hint,
  fallback, range, compound-key, merge and resource comparisons: 26,714 focused
  Python checks. All 109 library tests, 21 native integration tests, seven Node
  scenarios, formatting, all-target Clippy and inventory validation pass.
- The full size run on `978424910` remains active and protected. Combined
  registration of 343 wire-depth, 112 identifier-depth and 552 secondary-depth
  scenarios is prepared outside its frozen inputs and guarded on verified
  success. The subsequent full target is 184,599 Python checks, 614 Rust
  tests/doctests and seven Node scenarios; it has not started.
- Aggregation now resolves ordinary secondary hints by name or pattern and uses
  the shared entry/seek and suffix-merge executors. Source sort order, projection,
  skip/limit stages and residual buffering retain aggregation semantics. The
  source keeps its index incarnation until EOF; drained residual buffers can
  continue after index removal. A blocking `_id` sort under a secondary hint does
  not inherit primary-index EOF shortcuts.
- Eligible aggregation FETCH/IXSCAN alternatives now share the cold-trial
  executor with find. Pipeline output adapters preserve source projections,
  materialized document caches and empty-row compression. Candidate cardinality
  stages run before trial output, and owned rows survive later updates/deletes.
  Covered and automatic secondary plans, general OR,
  intersection, blocking-sort and merge trials and the wider resource/concurrency
  audit remain open. Arithmetic expressions such as `$add` remain a separate
  existing gap; the hint matrix uses implemented `$ifNull` projections.
- Mutation probes exposed two additional aggregation execution differences.
  Direct `$count` after eligible trials lowers to a blocking group on the
  reference and prepares its result before an empty first batch. Mako now
  retains that count in constant space while keeping the index dependency.
  A transform before the count preserves the residual pipeline's later read.
- When a secondary index supplies all sort fields and its bounds enforce the
  predicate, the reference sorts keys before fetching documents. Aggregation now
  retains encoded sort keys and record incarnations, fetching each row when it
  is requested. Later unindexed updates remain visible; moved, deleted or
  replaced index entries are skipped. Other sorts continue to retain fetched
  rows. A native spill test checks lexical encoded-key order independently of
  BSON binary length order. Further covered plans and exact memory accounting
  remain open.
- Aggregation validation passes 9,022 new differential scenarios: 1,920 hint
  cases, 1,440 multikey plans, 270 index/collection lifetimes, 360 depth failures,
  4,572 trial cases, 144 trial mutations, 28 source-byte boundaries and 288
  mutations after sorting. The final candidate also passes 10,032 existing hint
  cases, 3,448 aggregate cases and 1,041 aggregate-sort cases: 23,543 Python
  comparisons on that executable. The unchanged shared find-trial adapter passed
  another 4,276 regressions on the preceding candidate.
- All 110 library tests, 21 native integration tests, eight Node scenarios,
  formatting, all-target Clippy and inventory validation pass. The new Node
  scenario exercises aggregate hints, sorted merges, index replacement, retained
  residual buffers and trial-owned results across writes.
- The full size run on `978424910` remains protected and active. Registration
  of the 1,007 wire/identifier/secondary-depth checks, 9,022 aggregation cases
  and additional Node scenario is prepared outside its frozen inputs and guarded
  on verified completion. The subsequent full target is 193,621 Python checks,
  615 Rust tests/doctests and eight Node scenarios. It has not started, and these
  focused checks do not establish complete support.

- Added native `count` command execution and PyMongo/Node estimated document
  counts. Namespace lookup supports names and collection UUIDs, including UUID
  survival across renames and rejection after removal. The parser follows the
  tested numeric conversions, negative-limit magnitude, ignored `fields`, help,
  Stable API, simple collation and standalone read-concern behavior. The
  [count command](https://www.mongodb.com/docs/v8.0/reference/command/count/)
  and pinned 8.0.38 raw probes provide the reference contract.
- Unfiltered counts traverse index nodes without fetching documents. Exact
  single-interval COUNT_SCAN paths compare encoded keys without BSON
  reconstruction, while still requiring ready indexes and deduplicating multikey
  entries. Inexact filters and multi-interval scans retain decode-depth checks,
  including a physical key visited between disjoint identifier bounds. Sparse
  hints count only indexed documents. Trailing predicates on a compound index
  cannot turn a fallback scan into an exact count merely because their interval
  happens to cover every key.
- Count skip and limit apply after classic candidate selection. Count-specific
  enumeration includes common identifier bounds with simple OR branches and
  multikey candidates with residual expressions. Reference probes and error
  positions around the 101-result trial threshold distinguish this behavior
  from early limit termination. Existing find/aggregation eligibility remains
  unchanged; their broader planner audits remain open.
- Count validation passes 12,682 new Python comparisons: 559 parser cases,
  8,400 query/hint/cardinality cases, 600 secondary-depth cases, 11 UUID/driver
  observations, 1,270 trial cases, 1,344 trial error cases, 408 exact-bound depth
  cases and 90 identifier-depth cases. The final candidate also passes 12,358
  existing catalog, hint and index-depth cases, for 25,040 focused Python checks.
  All 111 library tests, 21 native integration tests, nine Node scenarios,
  formatting, all-target Clippy and inventory validation pass. A native test
  verifies encoded counts over unreadable document bodies, multikey deduplication,
  readiness checks, rollback, reopen and counts after committed mutations.
- Count remains partial. Positive deadlines, automatic secondary planning,
  general OR/intersection plans, remaining tightness and cache behavior, nonbinary
  collation, causal reads, sessions, transactions and distributed counts remain
  open. Driver `countDocuments` emits a general `$group` pipeline, which is still
  pending. The inventory now records 19 partial and 141 pending commands, with
  complete support explicitly false.
- The full size run on `978424910` remains active and protected. Combined
  registration now includes depth, aggregation and count checks, with a subsequent
  full target of 206,303 Python checks, 616 Rust tests/doctests and nine Node
  scenarios. The guarded registration and run scripts are prepared outside
  frozen inputs. They have not been applied or started.

- The protected full run on `978424910` completed with terminal status zero.
  Its verifier confirms 183,592 Python checks, 611 Rust tests/doctests and seven
  Node scenarios, with all 73 runtime inputs and the pinned executable unchanged.
  The archived integration report and verification record preserve that exact
  source result. The newer depth, aggregation and count matrices are now
  registered in the main suite. Its next full target is 206,303 Python checks,
  616 Rust tests/doctests and nine Node scenarios; this is a new run, not an
  expansion of the completed result.


### General grouping and accumulators

- Added a native hash aggregation stage for arbitrary supported key expressions,
  with sum, count, average, first, last, minimum, maximum, push, add-to-set and
  merge-objects accumulators. PyMongo and Node `countDocuments` use this general
  stage with their emitted match, skip and limit pipelines.
- Numeric sums retain a compensated binary expansion and a separate decimal
  total. Integer overflow can recover after cancellation; Decimal128 arithmetic
  uses 34-digit binary conversion and rounded division. Classic and newer group
  execution retain their observed constant-sum, integer-average, numeric-tie and
  merge-objects error differences. The reference is the pinned 8.0.38 executable
  and the public [group](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/group/)
  and [sum](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sum/)
  specifications.
- Group keys use canonical scalar hashes with collision checks over shared
  containers. External runs serialize the value graph without expanding repeated
  subtrees. Partial accumulator states preserve numeric precision and input
  order across spills. Array accumulators enforce their own memory limit.
  Downstream limits release grouping and spill state.
- Eligible group source plans rerun the selected index plan after trials, matching
  the newer executor's ownership of rows at an empty first batch. Classic groups
  keep trial results. Tests mutate documents, remove indexes and drop collections
  between the aggregate command and getMore.
- Raw BSON checks preserve undefined keys, symbols and nested containers,
  including the reference's missing-to-null rule for a group key object with
  one field. Point-read plans and sorts after projections retain the observed
  classic group semantics.
- The final candidate passes 7,427 new Python checks and 22,411 existing
  arithmetic, aggregation, sort, index-trial and count regressions: 29,838 total.
  All 115 library tests, 21 native integration tests and ten Node scenarios pass,
  as do formatting and all-target Clippy. The verifier checks source/test hashes
  and archives candidate/log provenance in `group-verified-evidence.json` under
  the external target directory. The already-running full suite remains pinned
  to `7b32dfdc4`; its executable and runtime files are protected.
  Main-suite registration and compatibility-inventory updates for grouping will
  follow that run's verification, so its report retains its original scope.
- Group support remains partial. Other accumulators, distinct/first/last index
  rewrites, covered count paths, broader expression/pipeline rewrites, exact
  resource accounting across all execution layouts, collation, sessions,
  transactions and distributed grouping remain open. Accumulator inventory and
  the expression-name audit (including sum and sample standard deviation) still
  need explicit coverage in the completion gate. Newer-executor expression type
  names for deprecated BSON values also remain open: a type projection after a
  group can report a symbol as a string even though the raw group reply preserves
  the symbol tag.
- The prepared next full run copies its executable, runtime tests, fixtures and
  inventory into a private directory after compilation. Its verifier checks that
  snapshot, allowing implementation work to continue without changing the run's
  inputs. The current protected count run is unchanged.

### Standard-deviation accumulators

- Added `$stdDevPop` and `$stdDevSamp` to native grouping. Online second moments
  use double arithmetic for every numeric BSON type and merge partial states
  across group spills. Missing and non-numeric inputs are ignored. Groups with
  no numeric inputs return null; sample deviation also returns null for one
  numeric input. The public [population](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/stddevpop/)
  and [sample](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/stddevsamp/)
  specifications and pinned 8.0.38 probes define these behaviors.
- A 520-observation BSON fixture checks NaN signs, payloads, signaling values,
  infinities and decimal conversion. Classic accumulation keeps the incoming
  NaN during addition; the newer executor keeps the existing NaN. Native tests
  also force multiple group spills and merge empty and populated partial states.
- The focused matrix covers 2,400 numeric cases, 456 parser cases, 567 composed
  pipelines, 48 cursor-mutation cases and two memory-limit/spill cases. A Node
  driver scenario uses strict Stable API v1 and mixed decimal/integer inputs.
  All 3,473 new Python comparisons pass, alongside 7,427 previous group checks
  and 22,411 existing arithmetic, aggregation, sort, index and count checks:
  33,311 focused Python checks in total. All 117 library tests, 21 native
  integration tests, eleven Node scenarios, formatting and all-target Clippy
  pass. `stddev-verified-evidence.json` archives the candidate, log hashes and
  188 source/runtime hashes in the external target directory. No complete-support
  claim follows from this increment.
- The prepared registration now includes 10,900 group checks in total and two
  group driver scenarios. Its next full target is 217,203 Python checks,
  622 Rust tests/doctests and eleven Node scenarios. The active count run still
  reads the original files and executable. Registration remains deferred until
  that run is verified. Twelve accumulators have partial implementations and
  eleven remain pending; their expression and window-function forms also need
  separate implementations and audits.
- Follow-up probes found additional expression-driven switches to classic
  grouping, including array access, size, type, slice, membership, and logical
  and/or expressions. These switches can persist after constant folding or dead
  branch removal. The current prefix-based classifier does not cover them;
  this remains a concrete optimizer gap for the next increment.


### Expression-driven group execution

- Group execution now preserves expression compatibility decisions made during
  parsing and optimization. Array access, size, slice, membership and type
  inspection can require classic grouping even when their expressions later
  fold to constants or disappear from dead branches. Literal data containing
  operator names does not affect that decision.
- Boolean simplification requires more precise handling: removing identity
  constants from a multi-operand and/or expression can require classic grouping,
  while an original singleton expression stays eligible for the newer executor.
  Query and projection expressions retain their own parse-time rules. Adjacent
  groups can share the newer executor; surviving stages between them end that
  prefix. These decisions preserve numeric ties, NaN payloads, average precision,
  error codes and source-trial ownership across cursor batches.
- The final candidate passes 7,136 new Python comparisons: 5,808 expression
  cases, 1,232 stage-boundary cases and 96 cursor-mutation cases. It also passes
  10,900 existing group checks, 22,411 source/aggregation/count checks and 36,033
  conditional, comparison, query, type and array-expression checks. The total is
  76,480 Python checks, plus 117 library tests, 21 native integration tests and
  eleven Node scenarios. Formatting and all-target Clippy pass. The external
  `group-execution-verified-evidence.json` and source archive preserve all 189
  source/runtime hashes and the tested executable.
- The earlier full run on `7b32dfdc4` completed successfully with 206,303 Python
  checks, 616 Rust tests/doctests and nine Node scenarios. Its archived report
  and verifier retain that original scope. Grouping, standard deviation and
  execution-selection checks are now registered in the main suite. The next full
  target is 224,339 Python checks, 622 Rust tests/doctests and eleven Node
  scenarios. That run will use a private copy of its executable, tests, fixtures,
  inventory and Node project so later implementation cannot alter its inputs.
- The completion gate now includes a separate inventory of group accumulators.
  Twelve have partial implementations and eleven remain pending. The next work
  covers firstN, lastN, minN and maxN, including initializer timing, numeric
  validation, bounded memory, spill merges and exact BSON tie behavior. Distinct
  and indexed first/last rewrites, covered plans, broader optimizer/error-context
  behavior, resource accounting, collation and distributed execution remain open.
  Complete MongoDB 8.0 support remains false.


### First and last N accumulators

- Added native `$firstN` and `$lastN`. Each group evaluates `n` against its
  expanded key. Bounded sequences retain input order through spill merges, and
  large legal capacities allocate storage only as rows arrive. Classic firstN
  continues evaluating inputs after filling; newer firstN skips them (corrected
  by the ranked-accumulator increment below). Missing inputs
  become null; raw BSON tests preserve undefined, symbol and nested values.
- Constant, dynamic and classic initializers retain the reference's distinct
  validation timing and error codes. Newer groups validate constant capacities
  before reading existing collections, even for empty first batches. Classic
  groups defer validation until their first row. Decimal boundary tests include
  the classic conversion's rounding and double-comparison behavior. Conditional
  initializer tests also cover the reference's early conversion failures and
  whole-root versus field access.
- Fixed group-key inclusion syntax and expression-object field-name validation.
  Numeric or Boolean fields directly inside a group-key object are rejected
  unless expressed explicitly as constants. Constructed expression objects
  reject invalid field names; `$literal` continues to preserve BSON data.
- The final candidate passes 14,040 new Python comparisons and 40,522 existing
  aggregation and expression checks, for 54,562 total. All 118 library tests,
  21 native integration tests and twelve Node scenarios pass, along with
  formatting and all-target Clippy. A native test forces repeated spills with
  different per-group capacities. The preceding candidate separately passed
  40,447 group/source regressions before the shared field-name validation fix;
  its source archive records that distinction. `group-n-verified-evidence.json`
  and `group-n-v5-source.zip` preserve the final executable and 194 input hashes.
- Registered the new cases and Node scenario in the main suite. It now includes
  32,076 group comparisons; the next full target is 238,379 Python checks,
  623 Rust tests/doctests and twelve Node scenarios. The current full run remains
  pinned to the private snapshot of `ee6cac839`, with its original target of
  224,339 Python checks. The prepared next full run waits for that run's result.
- Fourteen group accumulators now have partial implementations; nine remain
  pending. Next are minN and maxN, including their exact BSON tie ordering and
  bounded merges. Their expression and window forms, other accumulators,
  remaining initializer/executor optimizations, indexed rewrites, exact memory
  accounting, concurrency, collation and distributed execution remain pending.
  The completion gate continues to reject a complete-support claim.


### Minimum and maximum N accumulators

- Added `$minN` and `$maxN` using bounded heaps, with no allocation proportional
  to a requested capacity before input arrives. Null, undefined and missing
  inputs are ignored. Arrays and objects remain whole values. Selection retains
  the input BSON representation, including NaN payloads and equal numbers with
  different tags. Classic minN preserves retained input order for ties; classic
  maxN reverses it. The newer path follows the pinned Linux reference's heap and introsort permutations.
- Shared N parsing now preserves the min/max-specific non-object error code.
  Initializer limits, root access and numeric validation reuse the first/last N
  implementation. Fixed dynamic no-default switch errors inside newer group
  initializers, including nested switches. Classic and constant-folding errors
  keep their existing behavior. Separate query and other expression execution
  contexts still need the broader error-code audit.
- The final candidate passes 19,376 new differential checks and 14,040 first/last
  N regressions, for 33,416 Python checks. These include 2,280 tie-order cases,
  256 raw BSON cases and 3,520 initializer/input error-order cases across all
  four N operators. All 119 library tests, 21 native integration tests and
  thirteen Node scenarios pass, with formatting and all-target Clippy. A native
  test forces repeated spills with different per-group capacities and null
  inputs. The preceding candidate separately passed 32,076 group regressions
  before the scoped switch-code fix. Its source archive preserves that
  distinction. `group-minmax-verified-evidence.json` and
  `group-minmax-v3-source.zip` identify the final executable and 203 input hashes.
- Registered the new tests and driver scenario in the main suite. It now has
  51,452 group comparisons. The next full target is 257,755 Python checks,
  624 Rust tests/doctests and thirteen Node scenarios. Its prepared private
  snapshot run supersedes the unstarted first/last N full run and waits for
  the existing full run on `ee6cac839` to finish.
- Sixteen group accumulators now have partial implementations; seven remain
  pending. Next are top, bottom and their N forms. Remaining work includes
  expression/window forms, other accumulators, optimizer/index rewrites,
  initializer and error-context audits, exact resource accounting, tie behavior
  across other reference builds and spill layouts, concurrency, collation,
  transactions and distributed execution. Complete support remains false.


### Top and bottom accumulators

- Added `$top`, `$bottom`, `$topN` and `$bottomN`. Bounded heaps store each
  compound sort key separately from its output, allocate only as inputs arrive,
  and retain both through spill merges. Both N forms return selected outputs in
  sort-pattern order. Missing outputs become null; raw BSON values and newer
  heap permutations are preserved. Classic ties retain input order.
- Sort-key traversal follows the selected group executor. Classic execution
  evaluates sort fields as expressions. Newer independent paths use field
  traversal, while shared prefixes use positional key generation. Indexed
  terminal arrays remain whole values while participating in parallel-array
  validation. Tests cover numeric field names, ambiguous paths, nested arrays,
  compound directions, metadata validation and empty patterns. Metadata patterns
  select classic grouping.
- Corrected shared N execution behavior found by input-error probes. Newer
  firstN stops evaluating input after reaching its capacity; classic firstN
  continues. Invalid computed nonnumeric state preserves input-error precedence
  for last/min/max and ranked N operators, including min/max skipping nullish
  values before reporting the state error. Newer N input switches use their
  executor-specific error code. The wider expression-context audit remains open.
- The final candidate passes 24,824 new comparisons, 53,171 existing group/sort
  comparisons and two oversized-key resource checks: 77,997 Python checks total.
  All 121 library tests, 21 native integration tests and fourteen Node scenarios
  pass, with formatting and all-target Clippy. Native tests force repeated ranked
  spills and verify classic/newer array-path differences.
  `group-ranked-verified-evidence.json` and `group-ranked-v4-source.zip` identify
  the final executable and 219 input hashes. Earlier candidates and their
  array-key failures remain separately archived.
- The older private full run on `ee6cac839` ended with a reference-server socket
  timeout while building its second oversized-key index. It is a failed full
  run. The isolated fixture passes on both servers with a 300-second client
  timeout; only that resource fixture receives the longer allowance.
  `full-group-v1-failure.json` records the failure and follow-up evidence.
- Registered the ranked cases and driver scenario in the main suite, bringing
  the group total to 76,276 comparisons. The next full target is 282,579 Python
  checks, 626 Rust tests/doctests and fourteen Node scenarios. Its frozen runtime
  supersedes the unstarted min/max full run; success requires a terminal passing
  run and verified report, not just the intended counts.
- Twenty group accumulators have partial implementations; three remain pending.
  Next are median and percentile, beginning with their parser, bounded numeric
  summaries, exceptional values and spill merges. Their expression/window forms,
  JavaScript accumulators, remaining optimizer/index rewrites, exact resource
  accounting, error contexts, concurrency, collation, transactions and distributed
  execution remain open. Complete MongoDB 8.0 support remains false.

### Group quantiles and aggregation command variables

- Added `$median` and `$percentile` group accumulators with bounded t-digest
  summaries, a 6,000-value input buffer and 2,000-point compression scale. Numeric
  inputs become doubles; NaNs and nonnumeric inputs are ignored, and infinities
  retain separate counts. Percentile results preserve requested order and
  duplicates. The implementation preserves the pinned reference's observable
  signed-zero and endpoint behavior. Spill partials carry weighted centroids and
  extrema. Native tests force repeated spills and check bounded retained memory.
- Added aggregation command `let`. Constants bind in declaration order, support
  dotted object and array traversal, and remain isolated between commands and
  interleaved cursors. `CURRENT` can be rebound. An unoptimized dependency scan
  rejects document-field references even in dead branches; runtime errors in
  unused branches remain unevaluated. Tests cover reserved names, unavailable
  builtins, missing values, raw BSON, validation precedence and Stable API use.
- Verification is recorded in `group-quantile-verified-evidence.json`; each run
  identifies its candidate and source archive. The final parser correction
  distinguishes a constant missing percentile list from a nonconstant expression.
  It adds 24 comparisons covering direct, folded and command-bound missing values.
  The earlier candidate's digest and shared-expression implementation remain
  byte-identical; its compression and expression-regression evidence is recorded
  separately from final-candidate checks.
- The final candidate passes 3,896 differential comparisons, 123 library tests,
  21 native integration tests and all fifteen Node scenarios, with formatting and
  all-target Clippy. The unchanged digest and shared-expression components also
  have 65 compression-boundary, 438 raw quantile and 34,107 expression-regression
  checks on the preceding candidate: 38,506 executed Python checks across the
  explicitly recorded versions. All 240 final input hashes match. The completion
  gate still rejects a complete-support claim, as required by the open inventory.
- Registered 2,489 quantile and 1,472 command-variable comparisons, plus the Node
  quantile scenario. The next full target is 286,540 Python checks, 628 Rust
  tests/doctests and fifteen Node scenarios, including 78,765 group comparisons.
  These are intended full-run counts, not a passing full-suite claim. The earlier
  ranked full run uses its own immutable runtime and must finish and be audited
  before starting the next full run.
- Twenty-two group accumulators now have partial implementations; the JavaScript
  accumulator remains pending. Median/percentile expression and window forms,
  remaining stages and expressions, optimizer/index rewrites, exact memory and
  failure accounting, error payloads, concurrency, collation, sessions,
  transactions, security and distributed execution remain open. The expression
  forms use exact selection and have a separate reference probe ready for the
  next increment. Complete support and inventory-audited status remain false.


### Document-local quantile expressions

- Added `$median` and `$percentile` expression forms in projections, predicates,
  update pipelines and composed aggregations. Arrays contribute direct numeric
  members; nested arrays, NaNs and nonnumeric members are ignored. Scalar numeric
  inputs retain the reference's double conversion, including signed and payload
  NaNs. Requested percentile order and duplicates are preserved.
- Implemented bounded-depth selection with a heap fallback. More than twenty
  requested percentiles use the shared deterministic sort. Differential cases
  cover signed-zero ties, adversarial orders, selection boundaries, arrays of
  500,000 values and 100,000 requested percentiles.
- Preserved deferred input evaluation, constant-validation precedence and the
  pinned reference's direct-field rename behavior. That observable reference
  defect is explicitly recorded in the compatibility inventory; nested inputs
  are tested separately. Shared quantile parsing and selection helpers preserve
  the existing group accumulator behavior.
- The final candidate passes 21,041 Python comparisons: 7,009 expression cases,
  ten large-array cases, 702 raw BSON/reference cases and 13,320 group regressions.
  All 124 library tests, 21 native integration tests and sixteen Node scenarios
  pass, along with formatting and all-target Clippy. Verification matches all
  264 input hashes and the executable in `expression-quantile-verified-evidence.json`
  and `expression-quantile-v4-source.zip`. Earlier failures and candidate evidence
  remain separately archived.
- Registered 7,019 new comparisons and the Node expression scenario. The next
  full target is 293,559 Python checks, 629 Rust tests/doctests and sixteen Node
  scenarios. These are intended counts; the earlier ranked full run remains
  separate and must finish and be audited before the next full run starts.
- Twenty-six expressions now have partial implementations. Next are the
  remaining array accumulator expression forms, followed by other expression
  families and stages. Window forms, JavaScript accumulators, resource and error
  audits, collation, sessions, transactions, security and distributed execution
  remain open. Complete support and inventory-audited status remain false.


### Sum, average, extrema and standard-deviation expressions

- Added `$sum`, `$avg`, `$min`, `$max`, `$stdDevPop` and `$stdDevSamp`
  expression forms. Single array operands contribute their direct members;
  multiple operands preserve array values. Numeric reductions share group
  arithmetic, while extrema preserve the first equal BSON value.
- Sum and extrema flatten eligible nested expressions and gather constants after
  variable operands. Single-operand array reductions and fully constant nested
  reductions retain their boundaries. Tests check rounding, equal numeric types,
  dead branches, errors on empty collections, group executor selection, variables,
  update failures, cursor batches and field-renaming pipelines.
- Moved numeric-to-double conversion into a shared arithmetic helper. This fixes
  canonical Decimal128 NaN payloads in both standard-deviation group executors
  and expression forms. Added explicit group regression cases for payload,
  signaling, sign and canonical-boundary conversion. Registered the previously
  missing `$sum` and `$stdDevSamp` expression names for projection error mapping.
- The final candidate passes 49,536 Python checks: 38,430 new expression
  comparisons, 64 group payload comparisons, 1,422 raw reference cases and
  9,620 existing numeric/quantile regressions. All 124 library tests, 21 native
  integration tests and seventeen Node scenarios pass, with formatting and
  all-target Clippy. `expression-accumulator-verified-evidence.json` records the
  executable and 231 verified input hashes; source is retained in
  `expression-accumulator-v2-source.zip`. Initial test failures remain archived:
  two missing operator registrations, unspecified natural row order in the
  test, and the Decimal128 payload conversion error.
- The main suite now targets 332,053 Python checks, 629 Rust tests/doctests and
  seventeen Node scenarios, including 78,829 group comparisons. These counts
  describe the next run and do not establish a passing full suite.
- The earlier ranked full run ended with EOF while a pooled raw connection
  continued a cursor. All 690 immutable runtime hashes still match, and its
  626 native tests/doctests passed, but its Python run failed. A 65-second idle
  probe reproduces the disconnect on Mako; the reference connection stays
  usable. The server and framing sources match the failed full-run commit.
  `ranked-full-failure.json` preserves this evidence. Fix the clean-idle socket
  timeout and rerun the resource fixture before starting the next full run.
- Thirty-two expressions have partial implementations. After the connection
  fix, continue with N-array and object-merge expressions. Window stages,
  JavaScript, remaining operators and stages, sessions, transactions, security,
  distribution, collation and full resource/error audits remain open. Complete
  support and inventory-audited status remain false.


### Idle connection lifetime

- Clean connections now survive socket timeout intervals before their first
  message and between complete messages. Once a frame begins, its existing
  I/O timeout still closes a stalled partial frame. Renamed the native server
  configuration field to `io_timeout` to reflect that distinction. Shutdown
  still closes live sockets and joins their workers.
- A native test crosses several short timeout intervals on fresh and established
  sockets, checks partial-frame expiry, and verifies shutdown with idle workers.
  A reference comparison crosses 65 seconds with an unused connection, an
  established connection and an open cursor on both servers. All three remain
  usable. The previously failing sorted-cursor fixture now passes.
- The final candidate passes 302 Python comparisons: thirteen protocol cases,
  three idle-lifetime scenarios and all 286 cursor resource cases. All 22 native
  integration tests and seventeen Node scenarios pass, with formatting and
  all-target Clippy. `idle-connection-verified-evidence.json` verifies the
  executable and 227 inputs archived in `idle-connection-v1-source.zip`.
- Registered the idle cases in the main suite. The next frozen full run targets
  332,056 Python checks, 630 Rust tests/doctests and seventeen Node scenarios.
  The prior full run remains failed. A new full-run success requires a terminal
  passing result and verified report; its intended counts alone are insufficient.
- Connection admission, partial-frame deadlines, response-write limits, other
  connection controls and the broader protocol audit remain incomplete. Continue
  the expression work while the full run uses its private immutable runtime.
  Complete support and inventory-audited status remain false.


### N-array expressions and search metadata context

- Added document-local `$firstN`, `$lastN`, `$minN` and `$maxN` expressions.
  Group accumulators and expressions share their numeric validation, bounded
  retention and BSON selection helpers. Expressions validate `n` before evaluating
  their array input and defer constant inputs until a document is visited.
  Large valid bounds allocate only as values arrive; retained values obey the
  reference's 100 MiB limit.
- Direct field operands retain the pinned reference's cached-path behavior during
  match/project renames. The inventory records this reference defect explicitly.
  Nested expressions still follow renamed dependencies. Comparisons cover empty
  collections, numeric bounds, tie ordering, raw BSON, error order, dead branches,
  group executor selection, updates, command variables and cursor batches.
- Ordinary queries now treat unbound `$$SEARCH_META` as a dynamic missing value.
  Pipeline use still validates the missing search stage. Keeping the query value
  dynamic preserves runtime error timing and empty-collection behavior across
  finds, counts, deletes, update filters and plan-cache clearing.
- The final candidate passes 56,176 Python comparisons: 33,188 N-expression cases,
  264 search-metadata cases, 912 raw reference checks, 8,808 group regressions and
  13,004 query/update/context regressions. All 124 library tests, 22 native
  integration tests and eighteen Node scenarios pass, with formatting and
  all-target Clippy. `expression-n-verified-evidence.json` records the executable
  and 249 input hashes archived in `expression-n-v3-source.zip`. Earlier failures
  remain preserved, including premature search-metadata errors and reference
  index creation rejected for insufficient disk space. The final run passed
  after clearing this task's rebuildable incremental compiler cache.
- The registered full suite now targets 365,508 Python checks, 630 Rust
  tests/doctests and eighteen Node scenarios. These are future targets. The
  ongoing full run on `63535871a` uses its own immutable runtime and still targets
  332,056 Python checks and seventeen Node scenarios; it has no verified final
  report yet.
- Thirty-six expressions now have partial implementations. Continue with
  `$mergeObjects` expression support, then the remaining expression and stage
  families. Window stages, JavaScript, sessions, transactions, security,
  distribution, collation and full resource/error audits remain open. Complete
  support and inventory-audited status remain false.


### Object-merge expressions

- Added `$mergeObjects` expression support. A single array operand supplies its
  immediate members; multiple operands are handled independently. Nullish
  operands are ignored. Later fields replace earlier values while retaining each
  field's first position, including nested objects, undefined and BSON symbols.
  The expression preserves operand boundaries and evaluation order; fully
  constant nodes fold even on empty collections and in dead branches.
- Extracted the existing group field-merging state into `object_merge.rs` so
  expression and group forms share replacement and partial-state behavior.
  Group executors retain their distinct type-error codes and memory accounting.
  Pipeline intermediates can exceed the output BSON limit and 100 MiB before
  later expressions reduce or overwrite them; final serialization still checks
  the BSON limit.
- The final candidate passes 30,350 Python checks: 13,108 new expression cases,
  984 captured reference observations and 16,258 existing group, expression and
  context regressions. All 124 library tests, 22 native integration tests and
  nineteen Node scenarios pass, with formatting and all-target Clippy.
  `expression-merge-verified-evidence.json` verifies the executable and 249 inputs
  archived in `expression-merge-v1-source.zip`.
- The registered full-suite target is now 378,616 Python checks, 630 Rust
  tests/doctests and nineteen Node scenarios. The ongoing full run still uses
  source `63535871a` and its own earlier target. Its passing Rust result and
  continuing Python progress do not yet establish a full passing report.
- Thirty-seven expressions have partial implementations. Continue with numeric
  arithmetic expressions, starting with addition and multiplication. The other
  expression/stage families and deployment, security, transaction, collation and
  resource audits remain open. Complete support and inventory-audited status
  remain false.


### Addition and multiplication expressions

- Added `$add` and `$multiply` with integer, double and Decimal128 promotion,
  integer overflow to double, date addition and ordered null/type validation.
  Numeric totals preserve the reference's decimal conversion and floating-point
  accumulation boundaries. Date addition rounds the preceding subtotal once,
  then converts each later operand. Only leading constants fold; nested and
  later operands retain their boundaries.
- Arithmetic expressions participate in both group executors. Group selection
  now configures expression execution through a shared AST visitor, preserving
  field dependency and rename traversal. Small expressions retain distinct type
  errors and leading-null simplification. At 100 operands, the newer executor
  uses a balanced tree with different null/type errors and floating-point
  grouping. Native and driver comparisons cover both paths, N initializers,
  empty collections, date extremes, NaN signs/payloads, updates, renames and let.
- The final candidate passes 39,674 Python checks: 9,306 new live comparisons,
  6,652 captured reference observations and 23,716 existing query, update,
  expression and group regressions. All 124 library tests, 22 native integration
  tests and twenty Node scenarios pass, with formatting and all-target Clippy.
  `expression-math-verified-evidence.json` verifies the executable and 254 inputs
  archived in `expression-math-v4-source.zip`. Earlier optimizer, error-order,
  large-arity and NaN-selection failures remain archived with their candidates.
- The registered full suite now targets 387,922 Python checks, 630 Rust
  tests/doctests and twenty Node scenarios. The ongoing full run on `63535871a`
  remains tied to its immutable runtime, earlier case totals and eventual
  terminal report. This increment's focused results do not establish a full
  passing run.
- Thirty-nine expressions have partial implementations. Continue with
  subtraction and division, then remaining arithmetic and expression families.
  Other stages, window operations, JavaScript, deployment, security, sessions,
  transactions, collation and full resource/error audits remain open. Complete
  support and inventory-audited status remain false.


### Subtraction and division expressions

- Added `$subtract` and `$divide` with fixed arity, numeric promotion, Decimal128
  subtraction and division, null handling and date subtraction. Decimal division
  shares its finite quotient calculation with averages, preserving preferred
  exponents, subnormal rounding, signed zero and special values. Date differences
  preserve classic wrapping and the newer group's overflow errors.
- Both operators participate in group keys, accumulators and N initializers.
  Constant folding, child evaluation order, type errors, zero-divisor errors and
  leading-null simplification retain the pinned executor distinctions. Tests
  exercise projections, query predicates, update pipelines, command variables,
  field renames, date bounds, decimal precision and NaN signs/payloads.
- The candidate passes 111,918 Python checks: 23,932 new live comparisons,
  16,824 captured reference cases and 71,162 existing arithmetic, average,
  expression, update and group regressions. All 124 library tests, 22 native
  integration tests and twenty-one Node scenarios pass, with formatting and
  all-target Clippy. `expression-binary-verified-evidence.json` checks the binary
  and 262 inputs archived in `expression-binary-v1-verified-source.zip`.
- The registered full suite now targets 411,854 Python checks, 630 Rust
  tests/doctests and twenty-one Node scenarios. The ongoing full run on
  `63535871a` remains isolated with its earlier target and runtime. Its eventual
  terminal report must be audited before claiming a full pass.
- Forty-one expressions have partial implementations. The next reference matrix
  covers absolute value, ceiling and floor. Other arithmetic/expression families,
  stages, window operations, JavaScript, deployment, security, sessions,
  transactions, collation and complete resource/error audits remain open.
  Complete support and inventory-audited status remain false.


### Absolute value, ceiling and floor expressions

- Added `$abs`, `$ceil` and `$floor` with integer widths, null handling and
  executor-specific type and absolute-overflow errors. Absolute value changes
  only the sign bit of Double and Decimal128 operands, preserving signaling NaNs
  and noncanonical encodings. Ceiling and floor quiet NaNs; decimal results
  quantize to exponent zero and become NaN when the integer cannot fit.
- Constant folding, command variables, query/projection use, updates, group
  keys and accumulators, N initializers and field rewrites have differential
  coverage. Numeric validation consumes shared intermediates without serializing
  them; object and array cases reach 256 MiB before reduction or type validation.
- The candidate passes 51,863 Python checks: 10,893 new live comparisons,
  4,266 captured reference cases and 36,704 arithmetic, query, update, expression
  and group regressions. All 124 library tests, 22 native integration tests and
  twenty-two Node scenarios pass, with formatting and all-target Clippy.
  `expression-unary-verified-evidence.json` checks the binary and 262 inputs
  archived in `expression-unary-v1-verified-source.zip`.
- The registered full suite now targets 422,747 Python checks, 630 Rust
  tests/doctests and twenty-two Node scenarios. The ongoing full run on
  `63535871a` remains tied to its private runtime and earlier target; it has not
  yet produced a verified full passing report.
- Forty-four expressions have partial implementations. Continue with remainder,
  rounding and truncation. Remaining expression/stage families, window operations,
  JavaScript, deployment, security, sessions, transactions, collation and full
  resource/error audits remain open. Complete support and inventory-audited
  status remain false.


### Remainder, rounding and truncation expressions

- Added `$mod`, `$round` and `$trunc` with integer widths, exact decimal remainder,
  ties-to-even rounding, truncation, signed zero and NaN handling. Precision
  accepts -20 and 100, matching the pinned reference despite the documentation's
  exclusive-bound wording. Rounding converts doubles to 34 decimal digits before
  quantization and preserves reference integer overflow behavior.
- Decimal quantization is shared with ceiling and floor. Round/trunc retain a
  normalized decimal when finer precision would exceed 34 digits; ceiling/floor
  retain their exponent-zero invalid result. Group-key constants, accumulation
  and N initializers preserve their separate validation and evaluation order.
- The candidate passes 105,824 Python checks: 38,556 new live comparisons,
  23,016 captured reference cases and 44,252 regressions. All 124 library tests,
  22 native integration tests and twenty-three Node scenarios pass, with
  formatting and all-target Clippy. `expression-round-verified-evidence.json`
  checks the candidate and 283 inputs in
  `expression-round-v2-verified-source.zip`.
- The registered full suite now targets 461,303 Python checks, 630 Rust
  tests/doctests and twenty-three Node scenarios. The ongoing full run on
  `63535871a` remains tied to its private runtime and earlier target; it has not
  yet produced a verified full passing report.
- Forty-seven expressions have partial implementations. Next are the four
  bitwise expressions, including their constant folding and classic group
  execution requirements. Other expression/stage families, window operations,
  JavaScript, deployment, security, sessions, transactions, collation and full
  resource/error audits remain open. Complete support and inventory-audited
  status remain false.


### Integer bitwise expressions

- Added `$bitAnd`, `$bitOr`, `$bitXor` and `$bitNot` with Int32/Int64 widths,
  sign extension, null handling, empty identities and numeric/type validation.
  Variadic expressions flatten matching children and fold constants after
  dynamic operands. Bitwise expressions select classic group execution even
  when optimization removes their branch.
- The candidate passes 134,534 Python checks: 43,206 new live comparisons,
  26,658 captured reference cases and 64,670 regressions. All 124 library tests,
  22 native integration tests and twenty-four Node scenarios pass, with
  formatting and all-target Clippy. The new Node fixture initially expected
  the wrong division error code; it passes against both implementations after
  correction. The original failure and corrected run remain in the evidence.
- `expression-bitwise-verified-evidence.json` checks the candidate and 282
  inputs archived in `expression-bitwise-v1-verified-source.zip`. The registered
  full suite now targets 504,509 Python checks, 630 Rust tests/doctests and
  twenty-four Node scenarios. The ongoing full run on `63535871a` remains tied
  to its private runtime and earlier target; no verified full pass is claimed.
- Fifty-one expressions have partial implementations. Next are `$binarySize`,
  `$bsonSize`, `$tsSecond` and `$tsIncrement`. Remaining expression/stage families,
  window operations, JavaScript, deployment, security, sessions, transactions,
  collation and full resource/error audits remain open. Complete support and
  inventory-audited status remain false.


### BSON sizes, timestamp components and deep-value cleanup

- Added `$binarySize`, `$bsonSize`, `$tsSecond` and `$tsIncrement`, including
  unsigned timestamp components, UTF-8 and legacy binary lengths, null handling,
  constant folding, field rewrites and group-specific type errors. BSON size
  checks preserve the reference's byte limits and its distinction between cached
  fields and untouched BSON when counting serialization depth.
- Expression literals now reject BSONColumn binary values and malformed legacy
  UUID/MD5 lengths, including inside arrays, objects and code-with-scope values.
  Computed values use iterative depth measurement and cleanup. An isolated test
  reproduced a MongoDB 8.0.38 destructor crash on repeated nested-array assignment.
  Mako now returns the type error and remains usable; the inventory records this
  reference defect and the suite includes 24 Mako survival checks.
- The candidate passes 101,889 Python checks: 19,982 new live comparisons,
  7,752 captured reference cases, 74,131 regressions and 24 survival checks.
  All 125 library tests, 22 native integration tests and twenty-five Node scenarios
  pass, with formatting and all-target Clippy. Earlier failed candidates and test
  fixtures remain archived. The cleanup fixture initially omitted the final
  empty cursor batch; the corrected fixture passes on the unchanged candidate.
- `expression-measure-verified-evidence.json` verifies the candidate and 303
  inputs in `expression-measure-v4-verified-source.zip`. The registered full suite
  now targets 524,515 Python checks, 631 Rust tests/doctests and twenty-five Node
  scenarios. The full run on `63535871a` still uses its original private runtime;
  this increment does not claim a new full-suite pass.
- Fifty-five expressions have partial support. Remaining expression families,
  dynamic variable binding, stages, sessions, transactions, security, distributed
  execution and full semantic/resource audits remain open. Complete support and
  inventory-audited status remain false.

### Array concatenation, reversal and integer ranges

- `$concatArrays`, `$reverseArray` and `$range` work in the implemented read,
  update, group and command-variable contexts. Concatenation folds consecutive
  constants and flattens nested concatenations without reordering operands.
  Range output uses BSON Int32 values and an exclusive endpoint. Tests preserve
  classic and newer group differences in nulls, missing values, errors and
  optimizer removal of unused argument bindings.
- Range construction checks the reference's 100 MiB allocation estimate before
  creating elements. Concatenation and array/object construction enforce the
  default 2,147,483,647-byte logical allocation limit. Boundary tests cover the
  exact limit and adjacent bytes without serializing oversized results.
  Stored BSON and native containers retain their distinct newer-executor costs.
  Newer array/object construction evaluates children right to left, and reversal
  constructs a native array even for empty and single-element inputs.
- Classic object allocation freezes at its first measurement, matching
  `DocumentStorage::snapshottedApproximateSize`. Source-cursor roots can still
  measure their current layout. Shared-value copying and temporary storage retain
  these snapshots and BSON provenance. Allocation measurement and native copying
  use iterative traversal for deeply nested shared intermediates. Captured
  reference fixtures cover scalar/container costs and reversed-array costs.
- A composed Node query exposed array-valued group identifiers sorting in the
  wrong order. The identifier-only sort now preserves the entire array, matching
  MongoDB's identifier index key generator. Compound and nested sort paths keep
  their array-element selection. The regression adds 1,440 comparisons across
  grouping, projections, replacement documents, metadata, limits and batches.
- Verification before the identifier-sort fix passed 162,946 Python comparisons,
  including 35,785 new expression cases. The final candidate changes only that
  sort special case and its regression fixture among the frozen source inputs;
  it passes 6,255 focused sort comparisons, 128 Rust library tests, 22 native
  integration tests and all 26 Node scenarios. Formatting and all-target Clippy
  pass. Evidence records the two candidate binaries separately; the earlier
  failing Node results remain retained. The registered full suite now expects
  561,740 Python cases, 634 Rust tests/doctests and 26 Node scenarios. A passing
  full run is still required.
- The earlier full run on `63535871a` ended with 420 internal-error differences
  in `secondary_type_boundaries` during a shared-disk exhaustion incident.
  Its 701 frozen inputs remain unchanged. All 5,440 cases in that test pass on
  the same binary with temporary storage in RAM. The failed run remains failed;
  `reductions-full-failed-audit.json` preserves its logs and the focused replay.
  New verification runs use an 8 GiB temporary filesystem and four Rust test
  threads to avoid competing for the nearly full host disk.
- Fifty-eight expressions have partial support. The next expression block is
  array set operations. Remaining expression and variable dependencies, stages,
  sessions, transactions, security, distributed execution and semantic/resource
  audits remain open. Complete support and inventory-audited status remain false.

### Array sets and find command variables

- Added `$setDifference`, `$setEquals`, `$setIntersection`, `$setIsSubset` and
  `$setUnion`. Set membership uses BSON equality, including equivalent numeric
  types, while retaining representative BSON values. Tests cover constant
  folding and cached operands, null and type errors, evaluation order, the
  100-argument execution boundary, update pipelines and nested/grouped results.
- Native set values retain their distinct allocation cost across owned copies
  and temporary storage. Union charges only unique values against the default
  2,147,483,647-byte limit. Boundary tests check the limit and adjacent bytes,
  duplicate inputs and competing null/error operands. Hashing traverses shared
  containers iteratively; a 40,000-level shared graph stays bounded on a small
  thread stack. General deep comparison and full resource audits remain open.
- Newer execution preserves native-set comparison behavior, including its
  existence fallback when two sets have no ordering. Set result order is
  unspecified. Mako uses canonical order for newer set results so equivalent
  sets remain interchangeable inside group keys and nested sets. Tests normalize
  only known set-result positions, preserving ordinary nested array order and
  BSON types.
- Source query execution discards private set-operand caches; computed projections
  and residual aggregation matches retain them. Find's separate parser now clears
  these caches too. Command `let` is accepted by find and binds constants before
  parsing query expressions, after command-envelope validation. Variables support
  declaration order, dotted traversal, `CURRENT` rebinding and cursor isolation.
- The final candidate passes 26,983 new Python comparisons: 25,345 set-expression
  checks and 1,638 find-variable checks. All 130 library tests, 22 native
  integration tests and 27 Node scenarios pass, with formatting and all-target
  Clippy. Another 33,712 comparisons cover query execution, grouping, arrays,
  aggregation variables, sorts and natural scans. The candidate passes 60,695
  Python checks in total. The registered full suite now expects 588,723 Python
  cases, 636 Rust tests/doctests and 27 Node scenarios. The prior commit's full
  suite is still running; this increment does not claim a passing full suite.
- Sixty-three expressions have partial support. Remaining expressions and variable
  dependencies, stages, sessions, transactions, security, distributed execution
  and complete semantic/resource audits remain open. Complete support and
  inventory-audited status remain false.

### Array truth tests and index lookup

- Added `$allElementsTrue`, `$anyElementTrue` and `$indexOfArray`, and expanded
  coverage of the existing `$in` expression. Truth tests inspect array members
  without flattening nested arrays. Tests cover all BSON value classes, numeric
  representations, NaNs and legacy undefined/symbol values.
- Index lookup returns the first equal element inside optional bounds. Bounds
  must be exact, nonnegative integers that fit signed 32-bit values. Evaluation
  checks the array, start and end before evaluating the search value. Nullish
  input skips the remaining operands; constant-folding errors still precede
  that runtime shortcut. Constant non-array inputs retain the optimizer's
  distinct validation error.
- Constant arrays use a hash lookup that retains every occurrence and checks
  equality after hash collisions. The shared BSON digest traverses container
  graphs without expanding repeated values. Tests cover duplicate positions,
  forced collisions, deep shared values and 400,000-element constant arrays.
  Source queries discard private lookup caches; projections and residual
  aggregation expressions retain them.
- `$allElementsTrue`, `$indexOfArray` and `$in` preserve the reference's classic
  execution requirement, including expressions removed during optimization.
  `$anyElementTrue` can use newer group execution and retains that executor's
  array-type error. Reads, update pipelines, command variables, field renames,
  group contexts and interleaved cursor batches have differential coverage.
- The candidate passes 41,002 new Python comparisons and 39,224 regressions,
  totaling 80,226 checks on the same binary. All 131 library tests, 22 native
  integration tests and 28 Node scenarios pass, with formatting and all-target
  Clippy. The registered full suite now expects 629,725 Python cases, 637 Rust
  tests/doctests and 28 Node scenarios. The earlier full run on `15f19a5e5`
  remains active; this increment does not claim a passing full suite.
- Sixty-six expressions have partial support. Remaining expression and variable
  dependencies, stages, sessions, transactions, security, distributed execution,
  collation and full semantic/resource audits remain open. Complete support and
  inventory-audited status remain false.

### Object and array conversions

- Added `$objectToArray` and `$arrayToObject` with ordered fields, both pair
  formats, null handling and precise malformed-pair validation. Repeated output
  keys keep their first position and take the last assigned value. Empty, dotted,
  dollar-prefixed and Unicode keys work; embedded null bytes fail validation.
- Classic and newer execution retain their distinct validation order and error
  codes. MongoDB 8.0.38's newer executor rejects object pairs in `v`/`k` order,
  while classic execution accepts them. Constant folding uses classic behavior.
  Null-producing conversions also preserve the tested group-initializer and
  conditional validation distinctions.
- Newly constructed containers retain their children's BSON allocation
  representation. Twenty-eight captured fixtures check classic/newer costs,
  owned copies and storage round trips. Differential tests exercise the exact
  2,147,483,647-byte logical limit and adjacent bytes, shared intermediates and
  serialization depth. The conversion builtins themselves do not impose that
  limit; surrounding constructors still enforce it.
- MongoDB documents duplicate source field names as unsupported by its query
  language. Raw duplicate-field characterization remains recorded separately,
  with differing classic/newer results. The ingestion and diagnostics audit
  stays open; these inputs are not normalized into passing conversion cases.
  See [MongoDB's duplicate-field limits](https://www.mongodb.com/docs/v8.0/reference/limits/).
- The final candidate passes 23,498 new Python comparisons and 39,224 existing
  array, query, conditional and group comparisons, totaling 62,722 checks on one
  binary. All 132 library tests, 22 native integration tests and 29 Node scenarios
  pass, with formatting and all-target Clippy. Earlier compiler, allocation,
  initializer and update-fixture failures remain in the candidate evidence.
  The update fixture now assigns identifiers in insertion order so its unsorted
  write checks exercise the same successful/error prefix on both scan strategies.
- The registered full suite now expects 653,223 Python cases, 638 Rust tests and
  doctests, and 29 Node scenarios. The earlier full run on `15f19a5e5` remains
  active on its private snapshot. This increment does not claim a full-suite pass.
  Sixty-eight expressions have partial support. Next are explicit field access
  and mutation expressions. Remaining expressions, stages, sessions, transactions,
  security, distributed execution, collation and full semantic/resource audits
  remain open. Complete support and inventory-audited status remain false.

### Durable cleanup progress

- Profiling the earlier full run found the cleanup worker repeatedly seeking
  through deleted prefixes inside RocksDB while holding the document store gate.
  Foreground requests waited for that gate. The run was still progressing; its
  frozen runtime and diagnostic stack traces remain preserved.
- Cleanup now commits a versioned continuation with each batch's deletions.
  It advances across document, index, generation and locator records, skipping
  completed prefixes on later batches. Empty legacy markers still work. Namespace
  validation rejects malformed continuations before deleting records, and the
  existing identity checks protect recreated collections and indexes.
- New storage tests cover every record kind, maximum-length keys, rollback,
  reopening after each batch and neighboring namespace preservation. All 134
  library tests, 22 native integration tests and 29 Node scenarios pass, alongside
  2,535 Python catalog, index, cursor and conversion comparisons. Formatting and
  all-target Clippy pass. This removes repeated prefix scans; it does not claim
  a fixed latency bound for an individual RocksDB seek.
- The registered full-suite target remains 653,223 Python checks and 29 Node
  scenarios, with 640 Rust tests and doctests. The older `15f19a5e5` full run
  remains active on its unchanged snapshot. No new full-suite pass is claimed.

### Literal field access and mutation

- Added `$getField`, `$setField` and `$unsetField`. Field names are literal keys,
  including dots, dollar prefixes, empty strings and Unicode. `$getField` permits
  computed names; mutations require constant strings. Parser and runtime tests
  cover missing inputs, nullish values, error precedence and deferred child
  evaluation. These operators retain classic execution even in unused branches.
- Mutation values preserve source BSON backing, cached field slots and original
  field order. Removing and restoring a field keeps its original position.
  Mutation resets the cached size snapshot; ordinary reads preserve it. Shared
  value graphs avoid copying repeated payloads. Two Rust tests check 480 captured
  allocation/value cases and 27 size-snapshot cases, including spill round trips.
- The name catalog and inventory had omitted `$unsetField`. A new 144-case test
  reproduced 24 projection error mismatches on the earlier candidate. Registering
  the name preserves the child's `InvalidPipelineOperator` error. The final
  candidate passes those cases. The omitted alias brings the inventory to 153
  expressions, with 71 partially supported and 82 pending. The inventory audit
  remains open.
- The final candidate passes 9,230 new Python comparisons, 136 library tests,
  22 native integration tests and 30 Node scenarios. Formatting and all-target
  Clippy pass. Another 40,331 array, query, conditional, group, memory-limit and
  cursor comparisons pass on that same binary, totaling 49,561 Python checks.
  Production and test sources remained unchanged after the candidate freeze.
- The registered full suite now expects 662,453 Python checks, 642 Rust tests
  and doctests, and 30 Node scenarios. The earlier `15f19a5e5` full run remains
  active on its unchanged private runtime. This increment does not claim a
  full-suite pass or complete compatibility. Expression-local `$let` bindings
  are next; remaining expressions, stages, sessions, transactions, security,
  distributed execution, collation and semantic/resource audits remain open.


## Expression-local lexical bindings

- Added `$let` with outer-scope initializers, nested shadowing, local field paths,
  and `CURRENT` rebinding. Command variables remain available in outer scopes.
  Parser checks retain the reference's argument, declaration and child-error
  precedence. Shared expression trees carry no mutable variable bindings;
  concurrent evaluations and cursor batches create independent lexical frames.
- Classic execution evaluates every initializer in declaration order. Native
  grouping can remove unused bindings, inline aliases and single uses, or retain
  repeated bindings. Constant branch selection affects those decisions. Group
  keys receive an additional boolean rewrite pass that accumulator inputs do
  not receive. Captured reference plans demonstrate that distinction and the
  treatment of missing constants. N initializers retain conversion behavior
  across inlined and retained bindings.
- Local reads preserve BSON values and populate the reference's field caches.
  A 240-row allocation fixture checks reads, repeated references, nested aliases,
  mutations, owned copies and private spill restoration. Additional comparisons
  cover strict Stable API use, updates, command bindings, pipeline rewrites,
  interleaved cursors, legacy Undefined/Symbol tags, shared values, serialization
  depth and allocation boundaries.
- The expression inventory now has 72 partial implementations and 81 pending
  entries. `$map`, `$filter` and `$reduce` are the next variable-scope consumers.
  Remaining expressions, stages, sessions, transactions, security, distributed
  execution, collation and full semantic/resource audits remain open. Complete
  support and inventory-audited status remain false.
- The final candidate passes 26,745 new Python comparisons and 45,461
  regressions, totaling 72,206 Python checks on one binary. All 138 library
  tests, 22 native integration tests and 31 Node scenarios pass, along with
  formatting and all-target Clippy. Production and tests remain unchanged
  after the final candidate freeze; the source archive retains earlier failed
  candidates and their different results.
- The registered full suite now expects 689,198 Python checks, 644 Rust tests
  and doctests, and 31 Node scenarios. The older full run on `15f19a5e5` remains
  active on its unchanged private runtime. Focused verification does not
  establish a current full-suite pass or complete MongoDB compatibility.


## Array mapping, filtering and reduction

- Added `$map`, `$filter` and `$reduce` with nested lexical scopes, outer command
  variables, `CURRENT` rebinding and independent cursor bindings. Parsing and
  optimization retain argument and child-error precedence. Nullish inputs,
  empty inputs, missing body results, reduction initializers and filter early
  termination follow the pinned reference. All three force classic grouping
  execution, including when they occur in unused branches.
- `$filter.limit` accepts positive integral 32-bit values and treats nullish
  limits as unbounded. Strict Stable API v1 rejects the option during parsing.
  The API context now reaches expression parsing in find, aggregation, count,
  update and delete commands, including command bindings and unused branches.
- Mapping counts each output value against the default 100 MiB memory limit;
  reduction counts its entire accumulated result. Filtering has no corresponding
  100 MiB result counter. Reduction checks accumulated nesting depth at the
  reference's periodic intervals, with exponential backoff when depth stays
  unchanged. The traversal memoizes shared values and populates object caches.
  A 128-row reference fixture checks allocation and BSON results through copies
  and private spill restoration. Boundary tests cover memory and depth limits,
  early failures, empty reductions and skipped checks between intervals.
- The final candidate passes 20,392 new Python comparisons and 72,206 existing
  comparisons, totaling 92,598 on one binary. All 139 library tests, 22 native
  integration tests and 32 Node scenarios pass, with formatting and all-target
  Clippy. Production and tests remain unchanged after the candidate freeze.
  The first resource fixture failed on its reference-side expected boundary:
  direct strings include 40 bytes of overhead, while the fixture used 24.
  The corrected fixture passes; that failure and unsuccessful allocation-probe
  attempts remain preserved separately from the final results.
- The older full run on `15f19a5e5` has now finished successfully: 561,740 Python
  checks, 634 Rust tests/doctests and 26 Node scenarios. Its frozen runtime and
  result record were verified. This validates that revision. The registered
  current suite expects 709,590 Python checks, 645 Rust tests/doctests and
  32 Node scenarios; a new isolated full run follows this commit.
- The expression inventory has 75 partial implementations and 78 pending
  entries. `$zip` is the next array expression. Remaining expressions, stages,
  sessions, transactions, security, distributed execution, collation,
  configurable server limits, cancellation and full semantic/resource audits
  remain open. Complete support and inventory-audited status remain false.


## Zipped arrays and constant allocation in query plans

- Added `$zip` with shortest and longest input handling, default expressions,
  nullish input behavior, argument and child-error precedence, deferred
  evaluation and classic grouping execution. Defaults are evaluated when input
  lengths differ, including defaults for columns that need no padding. The
  default output limit counts complete rows and excludes the outer array header.
- Missing defaults retain their internal array positions. BSON serialization
  omits those elements, while subsequent expressions still see their positions
  and missing types. Query predicates see the compacted BSON representation.
  Sorting and grouping preserve missing positions through private spill files;
  ordinary sort spill retains its existing BSON size bound. Tests distinguish
  missing elements from legacy BSON Undefined values and nulls, including
  comparison, set membership, group keys, accumulator inputs and stored updates.
- Query plans reparse folded constants through BSON. Bounded index planning also
  populates nested constant field caches. Whole scans, bounded index filters,
  absorbed projections and residual pipeline expressions therefore have
  different allocation costs. Reference fixtures cover 144 zipped values,
  60 execution contexts and 16 nested constant values. Copies and private spill
  restoration retain the measured layout. Boundary checks exercise source
  queries, projections, grouping, explicit hints, writes and the default limits.
- Earlier candidates remain preserved with their failures. One lacked constant
  reparsing and failed 30 allocation checks; its unordered group comparison also
  differed in batch order and was corrected with an explicit final sort. Another
  failed to compile a boxed transform pattern. Two later reference-side boundary
  assertions exposed timed multi-delete rechecks and cached index constants.
- The zip boundary checks exposed a timed multi-delete recheck gap. The
  reference can reevaluate its original predicate after yielding, with different
  constant allocation from the scan predicate. Zip scan tests use a false
  multi-delete predicate to isolate scan accounting. The following delete
  staging work addresses the separate recheck path.
- The final candidate passes 5,382 new Python comparisons and 92,598 earlier
  comparisons, totaling 97,980 on one binary. All 145 library tests, 22 native
  integration tests and 33 Node driver scenarios pass, with formatting and
  all-target Clippy. Production and tests remain unchanged after the candidate
  freeze. The full run on `196a5daea` remains active on its private runtime;
  focused verification does not establish a current full-suite pass. The
  registered suite now expects 714,972 Python checks, 651 Rust tests/doctests
  and 33 Node scenarios.
- The expression inventory now has 76 partial implementations and 77 pending
  entries. Remaining commands, expressions, stages, transactions, security,
  distributed execution, collation and semantic/resource audits remain open.
  Complete support and inventory-audited status remain false.


## Timed delete staging and snapshot rechecks

- Deletes retain staged record identities across real transaction boundaries.
  The default staging yield interval is 10 ms. A stage that reaches ten matches,
  2 MiB or end of scan drains immediately; a single delete removes its match
  in that same transaction. Otherwise a timed yield releases the store gate
  before staging resumes.
- A staged record from an earlier snapshot is refetched and checked against
  the original optimized predicate. The scan predicate keeps its own planned
  constant layout. Updated records use their current values; missing records,
  replaced incarnations and records that no longer match are skipped.
  Collection generation checks reject drop, recreation and rename.
- Batches drain in reverse staging order, with a default 5 ms budget. Remaining
  staged rows resume in another transaction and require rechecking. Refetches
  use transaction-aware reads so they can follow earlier writes in the same
  batch. A predicate error rolls back that batch while preserving earlier
  commits. Failed statements still contribute no count to the command reply.
- Eight new native tests force actual transaction boundaries without relying
  on wall-clock timing. They cover interleaved updates, record replacement,
  rollback after an earlier deletion, partial drains, document and byte caps,
  single deletes, nonmatching scans and collection identity changes. The 104
  new live comparisons cover default memory boundaries, byte-cap behavior,
  prior commits and partial drains under the actual default timer, against
  MongoDB 8.0.38. They are registered in the full suite.
- Earlier candidate failures remain preserved. One failed Clippy's test-module
  ordering check. Another used a read-only refetch helper after staged writes
  and failed four storage tests. A later test expected an obsolete division
  error code; a reference probe confirmed code 2 and the expectation was fixed.
- Custom staging/yield parameters, natural record order, index-backed delete
  planning, a broader concurrency/resource audit, cancellation and distributed
  execution remain open. Delete stays partial. The next array expression is
  `$sortArray`; complete support and inventory-audited status remain false.
- The final candidate passes all 104 new comparisons and 7,831 existing
  comparisons on the same binary. The 40 older staging checks also ran
  separately. All 153 library tests, 22 native integration tests and 33 Node
  scenarios pass, with formatting and all-target Clippy. Production sources
  and the original tests did not change after the candidate freeze; the
  supplemental timed-drain tests have their own frozen input archive.
- The registered suite now expects 715,076 Python checks, 659 Rust tests and
  doctests, and 33 Node scenarios. The full run on `196a5daea` is still active
  on its private runtime; these focused checks do not establish a current
  full-suite pass.

## Array sorting and comparison allocation

- `$sortArray` now parses whole-value and compound field ordering, evaluates
  its input without folding the entire sort, and retains separate classic and
  native group behavior. Whole-value comparisons operate on shared values.
  Field comparisons use BSON views, including missing-slot compaction, literal
  dotted names and canonical numeric array components. Conversion checks run
  when the comparator needs a key, with the default nesting, document and
  buffer limits.
- Classic document comparison populates caches for fields it visits. Those
  caches affect subsequent allocation accounting. The 320 captured allocation
  fixtures check sorted output, owned copies and spill restoration. A second
  native test sorts shared intermediates whose logical size exceeds `usize`
  without expanding them.
- The registered 6,163 live comparisons cover parsing and error precedence,
  BSON types, numeric sort directions, paths, tied keys, missing values, sets,
  optimizer behavior, writes, variable scopes, rewrites, concurrent cursors,
  strict API use and resource boundaries. The 192 resource comparisons include
  exact 16 MiB plus 16 KiB and 125 MiB conversion boundaries. Sorting ties use
  the existing independent ordering implementation.
- Native set results have unspecified member order. Tests preserve outer array
  order and ordinary nested-array order, but compare membership for nested sets
  with known provenance. A set of scalars sorted by a missing field has only
  equal keys and is also checked by membership. Numeric ascending and descending
  sorts of set results still require exact order. Failed earlier comparisons
  remain preserved rather than being reported as passes.
- A separate 260-case diagnostic exposed 41 planner depth differences at this increment.
  Ordered command `let` bindings build deep constants without a deep wire AST.
  With `$isArray` around a two-element `$sortArray`, MongoDB rejects constant
  object depth 194 in an absorbed aggregate projection, 195 in a find
  projection and 199 in native grouping. A dynamic array member shifts the
  native boundary to 200. Classic grouping and folded control expressions
  behave differently. These are planner serialization checks; the comparator guard alone does
  not implement them. The following planner increment addresses this diagnostic.
- The Node checks exposed an existing test defect: a small random cursor ID
  could be promoted to a JavaScript number and sent as a double in raw
  `getMore`. The test now retains BSON Long values. The new dotted-field sorting
  scenario also needed an explicit `$literal` wrapper. Both failed runs remain
  archived; neither required a production workaround.
- The final candidate passes all 6,163 new comparisons and 13,029 regression
  comparisons. All 155 library tests, 22 native integration tests and 34 Node
  scenarios pass, with formatting and all-target Clippy. Supplemental allocation
  fixtures passed on the unchanged production implementation. Source archives
  preserve the failed candidates and test corrections. The final evidence file
  records those changes separately from the production source.
- The earlier full run on `196a5daea` completed and was audited: 709,590 Python
  comparisons, 645 Rust tests and doctests, and 32 Node scenarios. That run
  predates zip, delete staging and array sorting. A new full run will use a
  private snapshot of this commit.
- The registered suite expects 721,239 Python checks, 661 Rust tests and
  doctests, and 34 Node scenarios. The expression inventory has 77 partial and
  76 pending entries. General planner serialization checks are next, followed
  by the remaining expression and command work. Collation, security,
  transactions, distributed execution and the remaining semantic and resource
  audits are still open. Complete support and inventory-audited status remain
  false.


## Optimized expression nesting in query plans

- Planner checks now measure canonical expression nesting after optimization,
  including `$const` wrappers, operator operand arrays, branch objects and nested
  projection paths. Constants retain shared storage; the check never expands a
  logical BSON graph. A native test exercises shared objects whose logical byte
  size saturates `usize` while their nesting remains measurable.
- Aggregation source filters and leading inclusion projections validate their
  serialization before collection access and source dependency fallback.
  Known-empty filters bypass expression cloning. Ordinary find plans validate
  existing collections after hint resolution; literal identifier point plans,
  empty plans and missing collections preserve their distinct behavior.
- Native group constant conversion validates nesting before accumulator
  initialization within each group. Earlier groups retain their error priority
  over later groups. Classic execution and missing collections preserve their
  captured behavior.
- Bound command variables remain expression references until optimization visits
  them. Quantile, bounded-array and field operators defer child optimization;
  expanding those references during parsing caused 281 false overflow errors in
  the first broad matrix. The new representation fixes those differences without
  materializing shared values.
- The registered new matrix contains 12,783 comparisons: 975 depth cases,
  8,100 operator cases, 1,512 planning-phase cases, 1,836 source-query cases and
  360 group error-order cases. All pass on the final binary, which also passes 20,137 regression comparisons, the original
  260-case diagnostic, 156 library tests, 22 native integration tests and
  35 Node scenarios. The shared-value test, formatting and all-target Clippy pass.
- Failed candidates and harness corrections remain in the validation record.
  These include the initial compile error, tuple/JSON-array comparison mismatch,
  command-variable substitution, source-filter handling and 48 group error-order
  differences. Copied V4/V5 shell launchers incorrectly called older Python or
  Node scripts; those runs are excluded from final evidence. Corrected launchers
  verify the frozen source and binary hashes before execution and use separate
  result paths.
- A separate 80-case byte diagnostic still has 57 differences on the final
  binary. Planner serialization must also enforce the 16 MiB plus 16 KiB object
  limit and 125 MiB buffer limit, with exact canonical BSON sizes and validation
  order. These cases are explicitly excluded from passing coverage. Remaining
  query/write planning paths, canonical metadata, configurable limits, collation
  and the full error-order audit remain open.
- The registered full suite now expects 734,022 Python comparisons, 662 Rust
  tests and doctests, and 35 Node scenarios. The preceding array-sorting commit
  still has its own full run in an immutable runtime. A full run of this planner
  increment has not yet been performed. The inventory remains 153 expressions:
  77 partial and 76 pending. Complete support and inventory-audited status remain
  false; byte limits are the next concrete planner gap.


### Planner BSON byte limits and serialization order

- Canonical expression serialization now validates the 16 MiB plus 16 KiB BSON
  object limit and 125 MiB buffer limit on the planning paths introduced above.
  It keeps shared constants shared, including values whose logical BSON size
  exceeds `usize`. Buffer failures occur during traversal; object-size failures
  occur after traversal. Competing depth and size errors preserve observed order.
- References retain their variable names and paths. Serialization preserves
  sort-direction BSON types, local binding names, optional arguments, canonical
  argument order, Boolean coercion and empty-object constants. Inclusion
  projections preserve included-field and computed-field ordering, explicit
  `_id` exclusion, nested paths and optimized object-expression wrappers.
- Query-expression cloning uses the reference's streaming serialization entry
  point, which starts its root object or array at a different nesting level from
  native constant conversion. Find clones computed expressions independently;
  aggregate pushdown serializes the complete leading inclusion projection.
- Added 2,042 live differential comparisons: 80 size boundaries, 450 competing
  depth/size errors, 936 exact byte boundaries across expression families and
  BSON widths, and 576 projection size/order cases. All pass together with the
  existing 12,783 planner comparisons and 20,137 expression regressions.
  The final binary also passes 158 library tests, 22 native integrations and
  36 Node scenarios. Formatting and all-target Clippy pass.
- Native tests compare 122 captured canonical expressions and 31 projections.
  Explain spells Boolean coercion as `$coerceToBool`; cloning spells it `$and`.
  The expression fixtures record that normalization. Projection fixtures wrap
  their expected document to prevent PyMongo from moving a top-level `_id`.
- Development failures remain recorded separately: the initial reference-type
  compile error, 20 find nesting differences, three canonical fixture differences,
  the projection fixture encoding issue, an exact-probe launcher syntax error,
  and a host/container path mismatch in the verification guard. Corrected final
  runners verify frozen source and binary hashes before executing each suite.
- The registered full suite now expects 736,064 Python comparisons, 664 Rust
  tests and doctests, and 36 Node scenarios. The preceding array-sorting full
  run still owns its immutable runtime. No full-suite pass is claimed for this
  commit. The inventory remains 153 expressions, 77 partial and 76 pending;
  complete support and inventory-audited status remain false. Remaining planner
  paths and configurable limits stay open. The next implementation increment
  covers concatenation, splitting and case conversion/comparison expressions.

Reference behavior was checked against the pinned server and its
[expression serialization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[value serialization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/document_value/value.cpp),
[query-expression cloning](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/matcher/expression_expr.cpp)
and [projection serialization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/projection_node.cpp).


### String concatenation, splitting, case conversion and comparison

- Added `$concat`, `$split`, `$strcasecmp`, `$toLower` and `$toUpper` in Rust,
  with parser validation, canonical serialization, constant folding, lexical
  scopes, command variables, queries, updates, grouping and cursor execution.
  Case conversion is ASCII-only and length-aware across embedded NUL bytes.
- BSON coercion preserves six-significant-digit Double formatting, negative
  zero, Decimal128 cohorts and special encodings, Gregorian date boundaries,
  unsigned timestamps, and legacy Symbol/Code behavior. Native groups format
  timestamps differently and reject Code values accepted by classic execution.
  Out-of-range dates throw in classic execution; native case conversion returns
  the reference's formatted status text. Split and case-insensitive comparison
  select classic grouping during parsing, including when later folded away.
- Concatenation preserves sequential classic evaluation, reverse native
  binding order, adjacent-constant folding and group-key binding inlining.
  Operand use counts follow the balanced null/type checks. Classic strings
  require fewer than 16 MiB; construction also enforces the 125 MiB buffer cap.
  Native strings can remain larger intermediates. Entering a residual classic
  stage validates every string in a native group result before that stage can
  discard fields. Adjacent native groups and native count retain their paths.
- The final candidate passes 14,379 focused differential comparisons, 7,011
  captured reference comparisons, 89,810 regressions and eight additional
  boundary comparisons: 111,208 Python comparisons in total. It also passes
  160 library tests, 22 native integration tests and 37 Node scenarios, with
  formatting and all-target Clippy. Fixtures cover 3,644 BSON formats, 300
  allocation/storage observations and 31 new canonical expressions.
- Preserved failed candidates identified 22 initial native simplification
  differences, 42 extended pruning/size differences, and 20 pipeline-boundary
  differences. Corrected cases pass on the final candidate. Versioned source
  archives and `expression-strings-verified-evidence.json` retain the evidence.
- The registered full suite now expects 750,443 Python comparisons, 666 Rust
  tests and doctests, and 37 Node scenarios. The older array-sorting full run
  continues in its private runtime; this commit does not claim a new full-suite
  pass. The inventory has 153 expressions: 82 partial and 71 pending. Complete
  support and inventory-audited status remain false. Remaining expression
  families, sessions, transactions, security, distribution, collation and full
  semantic/resource audits remain open. String lengths, substrings and byte/
  code-point search are next.

Behavior was checked against MongoDB 8.0.38 and its
[classic expressions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[native string conversion](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/vm/vm.cpp),
[string allocation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/document_value/value_internal.h)
and [native constant evaluation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/optimizer/rewrites/const_eval.cpp).

### String lengths, substrings and search positions

- Added `$strLenBytes`, `$strLenCP`, `$substrBytes`, `$substrCP`, `$indexOfBytes`
  and `$indexOfCP`, plus the deprecated `$substr` alias. Parsing, optimization,
  canonical serialization, dependency traversal, queries, updates, scopes and
  native/classic grouping use the shared Rust expression evaluator. The alias
  serializes as `$substrBytes`. Substrings and code-point length select classic
  grouping during parsing, including in branches later removed by optimization.
- Byte substrings validate UTF-8 boundaries, truncate Double offsets and round
  Decimal128 offsets to the nearest even integer. Negative byte lengths retain
  the rest of the string. Code-point substrings require integral Int32 bounds
  and preserve length-before-start negative-value validation. String coercion
  shares the previously verified BSON formatter.
- Byte searches require the whole match to fit within the selected range.
  Code-point searches bound candidate starting positions, so a match may extend
  beyond the ending position. Empty-string and empty-match behavior preserves
  the reference's distinctions. Native search binds arguments before validation
  and checks bounds from right to left; classic execution short-circuits nullish
  inputs. Literal null, missing values, nested null expressions and group-key
  rewrites retain their tested pruning and N-initializer error differences.
- The final candidate passes 82,202 focused Python comparisons, 27,041 captured
  reference comparisons and 14,379 prior string regressions: 123,622 comparisons
  in total. It also passes 161 library tests, 22 native integration tests and
  38 Node scenarios, with formatting and all-target Clippy. Fixtures contain
  14,812 BSON/Unicode observations and 39 additional canonical forms, bringing
  canonical coverage to 192 expressions. The permanent cases include legacy
  BSON, lexical/command variables, update rollback, query movement, cursors and
  intermediate strings at the 16 MiB boundary.
- Versioned source archives, failed-candidate differences and
  `expression-string-positions-verified-evidence.json` preserve the evidence.
  An incorrectly selected development test launcher was stopped and corrected;
  final evidence uses the verified candidate and completed runs only.
- The registered full suite expects 832,645 Python comparisons, 667 Rust tests
  and doctests, and 38 Node scenarios. The older array-sorting full run remains
  active in its private runtime; this increment does not claim a new full-suite
  pass. The inventory now has 89 partial and 64 pending expressions. Complete
  compatibility and inventory-audited status remain false. Malformed UTF-8,
  complete error payloads, remaining optimizer/resource interactions and the
  broader command/operational gaps remain open. Trim expressions are next.

Behavior was compared with MongoDB 8.0.38 and its
[classic expression implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[native expression lowering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/stage_builder/sbe/gen_expression.cpp)
and [native string functions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/vm/vm.cpp).

### String trimming

- Added `$trim`, `$ltrim` and `$rtrim`, including parsing, constant folding,
  canonical serialization, dependency traversal and native/classic execution.
  Default whitespace follows the reference's explicit code-point set; custom
  sets preserve embedded NULs and enforce a 4,096-byte limit. Empty input still
  validates that limit. General Unicode whitespace classification is not used.
- Classic execution short-circuits nullish input; native execution binds both
  operands before validation unless optimization removes the second binding.
  Known-null inputs, group keys and N-accumulator initialization preserve the
  captured pruning and error differences. Classic results retain the 16 MiB
  string limit; native intermediates can be larger.
- The candidate passes 42,972 focused Python comparisons, 18,144 captured
  reference comparisons and 96,581 string regressions: 157,697 comparisons in
  total. It also passes 162 library tests, 22 native integration tests and 39
  Node scenarios, with formatting and all-target Clippy. New fixtures contain
  5,094 observations and 54 canonical forms, bringing canonical coverage to
  246 expressions. Cases include Unicode boundaries, legacy BSON, parser and
  optimizer errors, limits, variables, cursors and atomic update failures.
- Versioned input archives and `expression-trim-verified-evidence.json` retain
  the source, binary and validation records. The integration report's stale
  Node group/expression count is corrected from 26 to 30; all 39 scenarios
  were executed, including the four base and four index scenarios plus count.
- The preceding array-sorting full run has now passed: 721,239 Python checks,
  661 Rust tests and doctests, and 34 Node scenarios on source
  `614f56ee3e2958bf04d79714b62fb4ae1c50e62a`. Its immutable runtime and verified
  report remain separate from this increment. The next full run is prepared
  for the clean trim commit and expects 875,617 Python checks, 668 Rust tests
  and doctests, and 39 Node scenarios. No current-source full pass is claimed.
- The inventory has 153 expressions: 92 partial and 61 pending. Complete
  support and inventory-audited status remain false. Malformed UTF-8, full
  error payloads, optimizer/resource interactions and the remaining command
  and operational gaps stay open. Replacement and regular-expression families
  are next; replacement at empty byte boundaries requires a raw-string audit.

Behavior was compared with MongoDB 8.0.38 and its
[trim documentation](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/trim/),
[trim utilities](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/str_trim_utils.h),
[classic expressions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp)
and [native expression lowering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/stage_builder/sbe/gen_expression.cpp).

### First string replacement and nested native rewrites

- Added `$replaceOne` in Rust with parsing, canonical serialization, dependency
  traversal, scoped variables, queries, updates and group execution. It replaces
  the first matching byte sequence, preserves embedded NULs and prepends once
  when the match is empty. All three operands evaluate before type checks;
  invalid non-null types fail before null handling. Classic optimization visits
  children without folding the replacement expression itself.
- Native execution preserves binding elimination and error precedence for
  group keys and nested rewrites. Proving a replacement result is null requires
  known-valid types for every operand. A child rewrite can also remove unused
  outer bindings when the child's result remains dynamic. Those two properties
  stay separate. Surrounding string and arithmetic expressions preserve their
  captured pruning and N-initializer behavior.
- The verified candidate passes 40,336 focused Python comparisons, 14,745
  captured reference comparisons and 139,553 prior string regressions: 194,634
  comparisons in total. It also passes 163 library tests, 22 native integration
  tests and 40 Node scenarios, with formatting and all-target Clippy. Fixtures
  add 4,671 BSON/binding observations and 46 canonical forms, bringing canonical
  coverage to 292 expressions. Cases include legacy BSON, Unicode, overlapping
  matches, variables, deferred errors, cursors, update rollback and string limits.
- Preserved candidates exposed 63 initial binding-order differences, 144
  nested-null differences and 57 further nested-binding differences. All pass
  on the final candidate, including the expanded 10,692-case nesting matrix.
  Versioned archives and `expression-replace-one-verified-evidence.json` retain
  the source, binary, failure and validation records.
- The trim full run owns its immutable runtime at source
  `4d4dabe5760f2a46eeca8d8ce40fc307646218af`; its 668 Rust tests and doctests
  passed before the Python/driver run. It subsequently stopped at a reference
  server connection timeout, documented below. It remains separate from this increment.
  The registered suite now expects 915,953 Python comparisons, 669 Rust tests
  and doctests, and 40 Node scenarios. No current-source full pass is claimed.
- The inventory has 153 expressions: 93 partial and 60 pending. Complete
  support and inventory-audited status remain false. `$replaceAll` remains
  pending: empty matches insert at every byte boundary and can produce malformed
  UTF-8. Reference captures also show those bytes surviving inserts and pipeline
  updates. The next increment addresses BSON value, codec, storage and wire
  representation before implementing that behavior. Full error payloads,
  optimizer/resource interactions and the broader command/operational gaps
  remain open.

Behavior was compared with MongoDB 8.0.38 and its
[classic replacement expressions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[native lowering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/stage_builder/sbe/gen_expression.cpp)
and [native string functions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/vm/vm.cpp).

### Reference connection timeout in the full trim run

- The full trim run stopped before `group_ranked_n_dynamic` could issue its
  initial database drop to MongoDB. The reference log records connection 552
  accepted at 21:45:58.006 UTC and client metadata at 21:45:59.375, after the
  harness's one-second server selection deadline. Cleanup sent SIGTERM and
  MongoDB exited normally with status zero. This was not a comparison failure.
  All 833 frozen runtime inputs still match their snapshot; the failed run,
  exit status and logs remain preserved in `full-trim-v1-failure-followup.json`.
- Test clients now allow 30 seconds for server selection, matching the socket
  timeout used for large debug-build operations. Readiness probes explicitly
  keep one-second selection and socket limits. Neither path retries writes.
  A container probe delayed initial handshakes by 1.5 seconds: the explicit
  one-second setting failed as expected and the default setting completed.
- Ranked accumulator memory, cursor, dynamic-initializer and key tests passed
  all 2,336 comparisons on each of the committed trim and replacement binaries.
  The replay and connection checks are recorded in
  `connection-timeout-replay-v1/results.json`. The next full run uses a new
  private snapshot including `$replaceOne`; no full pass or complete support
  is claimed from this focused replay.

### BSON string bytes across storage and expressions

- Added an explicit raw-string value to a local copy of the pinned MIT-licensed
  `bson` 2.15.0 crate. Valid UTF-8 keeps the existing string representation;
  malformed payloads retain their exact bytes and BSON String type. The server
  codec handles nested documents, arrays and JavaScript scopes, preserves regex
  option order, and keeps field-name, structural and wire-depth validation.
  Generic Serde conversion rejects the new value instead of changing its type.
- String bytes now survive indexed reads, raw identifiers, updates, shared-value
  spills, cursor batches and restart. Comparison, ordered keys, type inspection,
  size checks and memory accounting recognize the raw representation. Covered
  concatenation, splitting, case conversion, replacement, trim and position
  operators follow the reference's byte behavior, including permissive handling
  that differs from full Unicode validation. Regex subjects with malformed
  UTF-8 are nonmatches; malformed pattern and option strings retain their
  distinct error codes and parser precedence.
- The final production candidate passes 8,878 focused raw-string comparisons,
  1,123 prior regex comparisons, 170 library tests, 22 native integration tests,
  40 Node scenarios, formatting and Clippy. Persistence checks compare both
  servers before and after restart, including nested updates, a unique index,
  raw identifiers and a 1 MiB payload. A prior candidate passed all 179,889
  existing string comparisons. Source comparison verifies that its string
  implementation is unchanged in the final candidate; the subsequent production
  edits affect only regex parsing/matching and catalog codec calls.
- Permanent fixtures retain 3,341 exact BSON round trips and 7,432 operator
  observations. Their provenance distinguishes successful reference responses
  from 24 requests that abort MongoDB 8.0.38: `$substrCP` starting exactly beyond
  a truncated final sequence. Mako returns `UnknownError` (8) for those requests
  and retains the connection. Separate safety checks exercise that behavior;
  these requests are not counted as passing reference comparisons.
- Raw field names, malformed variable/field paths, legacy Symbol/Code/regex text,
  complete error payloads and wider command/resource interactions remain open.
  A reference probe confirms that `$setField` can create malformed field names,
  so value-byte support does not close document-name representation work.
  `$replaceAll` remains pending; its implementation can now use the byte-preserving
  value and codec path. Inventory counts stay at 153 expressions, with 93 partial
  and 60 pending; complete support and inventory-audited status remain false.
- The committed replacement full run remains isolated at source
  `ed6619cf12cd55e294e97c4a05fdf8419a759535`, with 669 Rust tests and doctests
  passed before its differential run. The registered suite including this
  increment expects 924,855 Python checks (including the 24 separate safety
  checks), 676 Rust tests and doctests, and 40 Node scenarios. No new full-suite
  pass is inferred from the focused results.

Reference behavior was captured from MongoDB 8.0.38 and checked against its
[classic expressions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[string helpers](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/util/str.h)
and [trim helpers](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/str_trim_utils.cpp).

### All-match string replacement

- Added `$replaceAll` with nonoverlapping byte matching and insertion at every
  byte boundary for an empty search. Generated malformed UTF-8 remains a BSON
  String through expressions, cursor responses and pipeline updates. All three
  operands evaluate before type validation; invalid non-null types fail before
  null handling. The parser selects classic execution even if optimization later
  removes an unreachable replacement expression. Optimization visits children
  without folding the replacement itself.
- Output sizing checks the 125 MiB builder limit before the classic 16 MiB
  string limit. The implementation counts the result before allocating its
  buffer. Reference comparisons cover both boundaries, empty searches, shrinking
  and expanding results, raw string operands, Unicode, embedded NULs, overlapping
  candidates, scopes, nested expressions, N initializers and update rollback.
- The candidate passed 43,844 focused Python comparisons, 13,854 captured
  comparisons and all 40,336 existing `$replaceOne` regressions: 98,034 in total.
  It also passed 171 library tests, 22 native integration tests, 41 Node scenarios,
  formatting and all-target Clippy. The new fixtures retain 4,671 BSON/binding
  observations, 1,156 generated-byte observations and 46 canonical forms, bringing
  canonical coverage to 338 expressions. The build after adding fixtures produced
  the same runtime binary as the initial candidate. Versioned source archives,
  capture provenance and `expression-replace-all-verified-evidence.json` preserve
  the validation record.
- The inventory now has 94 partial expressions and 59 pending expressions.
  Remaining dependencies, malformed field/variable names, full error payloads
  and the broader semantic/resource audit remain open. Complete support and
  inventory-audited status remain false. The next expression increment covers
  `$regexFind`, `$regexFindAll` and `$regexMatch`; an initial reference probe has
  captured 23,013 parser, value, matching, binding and optimization observations.
- The full run at `ed6619cf12cd55e294e97c4a05fdf8419a759535` still owns its
  separate frozen runtime. Its results cannot establish a full pass for the
  subsequent BSON and replacement changes. The registered suite now expects
  968,699 Python checks, including 24 separate reference-crash safety checks,
  677 Rust tests and doctests, and 41 Node scenarios.

Behavior was compared with MongoDB 8.0.38 and its
[replacement implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp).
The [MongoDB 8.0 operator documentation](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/replaceall/)
also specifies case-sensitive matching without Unicode normalization.

### Regex expressions and nested bindings

- Added `$regexFind`, `$regexFindAll` and `$regexMatch` using the pinned PCRE2
  engine. Results preserve capture order, null placeholders for unmatched
  groups, code point indexes, nonoverlapping matches and empty-match advancement.
  Constant patterns compile during optimization without folding the expression.
  Classic and native execution retain distinct validation order and errors,
  including dynamic options and null, missing and undefined patterns.
- Native binding analysis recognizes known regex defaults when other string
  and arithmetic expressions consume them. Tests exercise those rewrites in
  group keys, accumulator inputs and N initializers, including competing errors
  and bindings eliminated by the reference optimizer.
- The final candidate passed 97,401 focused comparisons, including 36 checks
  immediately around the classic and native 125 MiB allocation boundaries.
  It also passed 66,078 captured comparisons and 57,792 existing shared-expression
  regressions: 221,271 Python comparisons in total. Validation includes 172
  library tests, 22 native integration tests, 42 Node scenarios, formatting and
  Clippy. The build with the permanent fixtures produced the same runtime binary
  as the candidate used for the captured replay and allocation boundaries.
- New fixtures retain 27,762 deduplicated BSON/error observations and 126
  canonical forms, bringing canonical coverage to 464 expressions. Capture
  hashes, versioned source archives and `expression-regex-verified-evidence.json`
  record the tested inputs and candidate. Failed intermediate candidates and
  their comparisons remain preserved.
- A separate 60-case large-subject resource sweep remains active on an earlier
  frozen candidate. Reference operations in this sweep can take several minutes
  each. Its pending results are not included in the passing totals above.
  Complete error payloads, malformed legacy pattern text and names, remaining
  expression dependencies, configurable limits and wider cross-command behavior
  remain open. Inventory counts are 97 partial expressions and 56 pending;
  complete support and inventory-audited status remain false.
- The registered suite now expects 1,066,160 Python checks, including 24
  separate reference-crash safety checks, 678 Rust tests and doctests, and 42
  Node scenarios. The full run at `ed6619cf12cd55e294e97c4a05fdf8419a759535`
  remains isolated from these later changes; no full pass is inferred for this
  candidate. The next arithmetic increment starts with `$sqrt`; a reference
  probe has captured 2,448 parser, numeric and optimizer observations.

Behavior was compared with MongoDB 8.0.38 and its
[classic regex expressions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[native lowering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/stage_builder/sbe/gen_expression.cpp)
and [native regex functions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/vm/vm.cpp).

### Square roots and unary null propagation

- Added `$sqrt` with Double results for integer/double inputs and Decimal128
  results for decimals. The decimal implementation computes an integer square
  root, preserves the preferred exponent for exact results, and compares an
  exact squared midpoint to round irrational results to 34 digits. It retains
  signed zeros and canonical NaN signs/payloads without a binary conversion.
  Negative arguments retain distinct classic and native domain errors.
- Native null propagation now recognizes unary results in enclosing arithmetic
  and string expressions. A separate regex-initializer rule preserves the
  observed difference between constant-null and constant-string inputs. The
  cross-operator tests cover `$abs`, `$ceil` and `$floor` as well as `$sqrt`.
- The candidate passed 28,915 focused comparisons, 31,287 captured comparisons
  and 19,026 existing unary, arithmetic and regex regressions: 79,228 Python
  comparisons in total. The focused tests include 7,563 numeric precision cases,
  exponent extremes, values beside perfect squares, malformed decimal encodings,
  parser phases, cursor batches, legacy BSON and update rollback. It also passed
  173 library tests, 22 native integration tests, 43 Node scenarios, formatting
  and Clippy. New fixtures retain 8,934 BSON/error observations and 27 canonical
  forms, bringing canonical coverage to 491 expressions.
- Versioned captures, source archives and `expression-sqrt-verified-evidence.json`
  record the candidate and its validation. Complete error payloads, remaining
  expression dependencies and the broader numeric, optimizer, resource and
  cross-command audit remain open. The inventory has 98 partial expressions
  and 55 pending; complete support and inventory-audited status remain false.
- The registered suite expects 1,095,075 Python checks, including the 24
  separate reference-crash safety checks, 679 Rust tests and doctests, and 43
  Node scenarios. The earlier full run and the separate large-subject regex
  sweep still own their frozen candidates. Their pending results are excluded
  from this increment's passing totals. The next increment addresses conversion
  expressions; an initial probe captured 5,516 alias and target-type observations.

Behavior was compared with MongoDB 8.0.38 and its
[classic square-root expression](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp)
and [native lowering](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/stage_builder/sbe/gen_expression.cpp).


### Typed conversions and lazy fallbacks

- Added `$convert` and all nine conversion aliases, including `$toUUID`. Parsing
  retains argument order and marks the classic execution requirement before
  optimization. Runtime evaluates target, input and format before validation;
  only conversion failures reach `onError`, while nullish input uses `onNull`.
  Missing fallback results remain missing in projections and updates.
- Numeric conversions cover the captured BSON type matrix, integer bounds,
  Decimal128 cohorts and special values, decimal string truncation, hexadecimal
  floating-point syntax and NaN payloads. Binary formats retain subtype checks,
  legacy subtype-2 embedded length bytes, Base64 padding behavior, uppercase hex
  and the reference's permissive UTF-8 byte validation. Date parsing includes
  calendar and textual formats, partial dates, ordinal/week forms, weekday
  adjustment, offsets, timezone abbreviations and microsecond overflow/truncation.
  The abbreviation table retains the upstream timelib MIT notice.
- Validation passed 51,298 focused comparisons and 4,608 captured UTF-8 cases:
  55,906 Python comparisons for the final production candidate. The focused suite
  covers 17,954 captured BSON/error fixtures, parser phases, enclosing operators,
  command and lexical variables, group initialization, cursor batches and update
  rollback. The candidate also passed 174 library tests, 22 native integration
  tests, 44 Node scenarios, formatting and Clippy. Another 170 captured canonical
  forms passed the native planner test, bringing canonical coverage to 661.
- Versioned failed and passing candidates, captures and source archives remain
  available alongside `expression-cast-verified-evidence.json`. Complete error
  payloads, general timelib chained/relative grammar, extreme calendar behavior,
  allocation limits and the wider numeric, cancellation and cross-command audit
  remain open. The inventory has 108 partial expressions and 45 pending; complete
  support and inventory-audited status remain false.
- The registered suite expects 1,146,373 Python checks, including the 24 separate
  reference-crash safety checks, 680 Rust tests and doctests, and 44 Node scenarios.
  The older full run and large-subject regex sweep retain their frozen candidates;
  their pending results are excluded from this increment's passing totals.
  Further work continues on conversion edge cases and the remaining API inventory.

Behavior was compared with MongoDB 8.0.38 and its
[classic conversion implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp),
[date conversion](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/datetime/date_time_support.cpp)
and [timelib grammar](https://github.com/mongodb/mongo/blob/r8.0.38/src/third_party/timelib/dist/parse_date.re).


### Conversion allocation and diagnostic limits

- Binary-to-string conversion now enforces the 16 MiB classic string allocation
  limit before an enclosing expression can use the result. Base64, Base64URL,
  automatic format and hexadecimal output use their encoded lengths. UTF-8 and
  UUID validation retains its order. These failures carry code 241 and remain
  catchable by `onError`; an input-expression failure still precedes conversion.
- An uncaught diagnostic includes the binary input as hexadecimal. Its BSON
  reply can exceed the separate internal document limit and produce code 10334.
  The reply limit is enforced after fallback evaluation. Aggregate optimization,
  initial execution and `getMore` add their observed diagnostic contexts, including
  the resulting differences in exact reply-size boundaries.
- The final candidate passed 244 new resource comparisons, 55,634 captured
  conversion regressions and 272 scope/update comparisons, totaling 56,150 Python
  checks. Resource cases compare full diagnostic byte lengths and SHA-256 hashes,
  as well as results and error codes. It also passed 174 library tests, 22 native
  integration tests, 44 Node scenarios, formatting and Clippy. Two resource
  launch attempts stopped before tests because their snapshot paths already
  existed; corrected launchers preserved those artifacts and passed.
- The registered suite now expects 1,146,617 Python checks, including 24 separate
  reference-crash safety checks, 680 Rust tests and doctests, and 44 Node scenarios.
  `expression-cast-resource-verified-evidence.json` records this candidate and
  its frozen sources. The older full run and large-subject regex sweep remain
  separate and are excluded from these passing totals.
- Full error payloads across commands and writes, the remaining allocation and
  cancellation audit, and general chained/relative date parsing remain open.
  The date investigation has captured another 2,644 observations for subsequent
  work. Complete support and inventory-audited status remain false.

Behavior was compared with MongoDB 8.0.38 and its
[classic conversion implementation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression.cpp)
and [BSON size limits](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/bson/util/builder.h).

### Write diagnostic truncation and reply limits

- Write batches retain their first two error messages. Each later message is
  cleared only if its own UTF-8 length exceeds 1 MiB. Successful statements do
  not count toward this threshold. Exact-limit messages remain intact.
- Each nested write-error document has a 16 MiB plus 16 KiB limit. The complete
  reply frame has a separate 16 MiB plus 32 KiB limit. Oversized replies return
  code 10334 without closing the connection. Reply validation follows batch
  execution, preserving later unordered successes and per-statement rollback.
- Query optimization now retains one error context per predicate node. A single
  implicit document conjunction contributes no node, while explicit single-child
  logical operators still do. Exact context lengths affect write-error truncation.
- The candidate passed 342 focused reference comparisons and 13,372 query,
  update, cursor and conversion-resource regressions, totaling 13,714 Python
  checks. It also passed 174 library tests, 23 native integration tests and
  45 Node scenarios, including unacknowledged write ordering and connection
  continuity. Formatting and Clippy passed. The first candidate's 24 context
  mismatches remain recorded; the corrected candidate passes those cases.
  `write-reply-verified-evidence.json` binds the results to the tested binary,
  source archive and per-run test input hashes.
- The registered suite now expects 1,146,959 Python checks, including 24 separate
  reference-crash safety checks, 681 Rust tests and doctests, and 45 Node scenarios.
  A new full run will use a private snapshot of the committed candidate.
  The earlier full run completed with 915,953 Python checks, 669 Rust tests and
  doctests, and 40 Node scenarios against commit
  `ed6619cf12cd55e294e97c4a05fdf8419a759535`. That result applies to its frozen
  source, rather than to later increments.
- Runtime find diagnostic contexts, remaining command and protocol metadata,
  cancellation, and general chained/relative date parsing remain open. The
  large-subject regex sweep is still pending on its separate frozen candidate.
  Complete support and inventory-audited status remain false.

Behavior was compared with MongoDB 8.0.38 and its
[write error generation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/ops/write_ops_exec.cpp),
[message size check](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/rpc/op_msg.cpp)
and [predicate optimization](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/matcher/expression.cpp).

### Cursor diagnostics, computed trial filters and reply nesting

- Find execution errors now include the namespace; continuation failures use
  the `getMore` context. Plan preparation has an explicit internal error phase.
  Cold plan selection retains its own diagnostic prefix, and active cached-plan
  failures retain their original messages. Aggregate cursors share these phase
  distinctions without adding an execution prefix to planning failures.
- Computed filters now participate in eligible hinted multikey plan trials.
  Their errors can occur before a requested empty initial batch. Tests also
  mutate documents after cursor creation to check that buffered trial results
  preserve their earlier values while later reads observe committed updates.
- The full run on commit `973acf618639412301b3e20fe9ffec33aa7246f6` passed
  681 Rust tests and doctests, then failed while reading an accepted deeply
  nested JavaScript-with-scope value. The raw BSON encoder counted the cursor
  wrapper against the document depth limit and closed the connection. Reply
  encoding now allows the three enclosing cursor containers. Request decoding
  and ordinary document encoding retain their existing limits.
- The current candidate passed 780 focused diagnostic and computed-filter
  checks, 10,537 query, variable, cursor and conversion checks, plus 10,269 depth
  and raw-BSON checks. The latter includes 24 separate
  reference-crash safety cases. It also passed 174 library tests, 24 native
  integration tests, 46 Node scenarios, formatting and Clippy. All 7,860
  additional plan-trial regression checks passed, bringing this candidate's
  Python validation total to 29,446 checks.
- The suite registers 780 new diagnostic and computed-filter checks. Its full
  expected counts are 1,147,739 Python checks, including 24 separate safety
  cases, 682 Rust tests and doctests, and 46 Node scenarios. A new full run will
  follow the verified commit; the failed run and earlier candidates remain
  preserved as separate evidence.
- Automatic secondary sorting remains incomplete. The separate
  `find_error_auto_sort` function retains six reference comparisons, including
  four known mismatches on the current candidate. MongoDB can stream an indexed
  sort and delay an expression error until `getMore`; Mako currently drains a
  blocking sort first. These checks are excluded from passing totals and remain
  required planner work. General chained/relative dates, the remaining command
  and operator inventory, and operational support remain open. Complete support
  and inventory-audited status stay false.

Behavior was compared with MongoDB 8.0.38 and its
[find executor](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/find_cmd.cpp),
[cursor continuation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/commands/getmore_cmd.cpp),
[cold plan selection](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/multi_plan.cpp)
and [cached-plan execution](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/cached_plan.cpp).


### Automatic sorted secondary scans

- Find and aggregation now inspect ready, visible secondary indexes when no
  explicit hint or identifier plan takes precedence. A single eligible ordinary
  index can provide the requested order, including equality prefixes, reverse
  traversal and merged suffix ranges. The selected cursor uses the existing
  index incarnation, key validation and planned multikey deduplication rules.
- The six `find_error_auto_sort` regressions now pass. The candidate also passes
  1,408 new comparisons covering both commands, computed filters/projections,
  errors before or after the opening batch, limits/skips, scalar/multikey
  values, writes between batches, index drop/recreation and hidden/sparse catalog
  exclusions. QueryPlanKilled text contains server-generated identities, so the
  lifetime checks compare its code, name and cursor cleanup. Invalid-hint
  catalog checks compare code/name; their six exact diagnostics remain a
  separate pending test.
- Rust validation passed 174 library and 25 native integration tests, formatting
  and Clippy. A new native test reopens the store and verifies that persisted
  multikey indexes support sorted cursors which observe later committed writes
  and report errors during continuation. All 47 Node scenarios pass, including
  a new driver test for streaming errors, range merges and index replacement.
  All 10,537 query, 780 diagnostic and 34,338 sort/secondary-index regressions
  also pass. This candidate's total is 47,069 Python comparisons, 199 Rust tests
  and 47 Node scenarios.
- Automatic selection remains partial. The retained `automatic_sort_competing`
  matrix has 288 cases and 164 mismatches: identifier alternatives, bounded
  multikey alternatives, multiple sorted indexes and sparse-index eligibility.
  These cases, the six exact invalid-hint diagnostics and sixteen `collMod`
  index-hiding cases are excluded from passing totals. The initial hiding test
  reached Mako's unimplemented-command error, code 59. All failed captures are
  preserved for the subsequent planner and catalog work.
- The suite registers 1,414 new Python comparisons and one Node scenario. The
  expected full counts become 1,149,153 Python checks including 24 separate
  safety cases, 683 Rust tests/doctests and 47 Node scenarios. The existing full
  run remains frozen on `5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`; it passed 682
  Rust tests/doctests and continues its earlier 1,147,739-check Python suite.
  Its outcome will not be presented as validation of these newer changes.

The reference-plan captures and MongoDB 8.0.38's
[sort candidate enumeration](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/query_planner.cpp)
guide this increment. General automatic trials, cache promotion/replanning,
covered/intersection plans, remaining commands/operators and operational support
remain part of the complete compatibility goal. Complete and inventory-audited
status remain false.


### Completion of the earlier large-subject regex sweep

The separate frozen regex V2 sweep finished successfully: 864 scope comparisons,
300 update comparisons and all 60 large-subject resource comparisons passed.
Its binary SHA256 is
`0028d1a53197d561f60ec8d32e85131dd8bc570080e48f4c95f155d8082ed8fd`.
The 455 captured source inputs and their archive were verified, and the results
are recorded in `expression_regex_large_sweep_provenance.json`. This closes that
previously pending run. It remains evidence for the older experimental candidate;
it does not establish a pass for the current binary or complete resource support.

### Sparse sorted scans and Stable API index visibility

The sparse-index increment extends the single-index sorted planner and fixes
bounds used by explicit hints and count. Sparse eligibility is evaluated per
predicate: null equality, inclusive null ranges and membership containing null
stay on FETCH except within value `$elemMatch`. Object `$elemMatch` retains
missing-child semantics. Null-only negated membership is treated like `$ne:null`,
including repeated null members; existing multikey restrictions still apply.
Sparse indexes require a compatible leading predicate and do not provide an
unbounded whole-index sort fallback. Ineligible sparse duplicates are discarded
before counting competing access paths.

Strict Stable API requests exclude sparse indexes before automatic selection or
hint resolution, including count and key-pattern hints with ordinary/sparse
duplicates. Direct probes of MongoDB Community 8.0.38 show that strict mode still
accepts sparse and background creation options, including when deprecation
errors are enabled. Creation now follows ordinary option validation. The wider
index option and exact error-payload audit remains open; the captured bucketSize
and storageEngine probes do not establish complete support for those options.

Validation for the immutable V3 binary currently includes:

- 2,080 sparse comparisons: selection 768, predicate scopes 1,216 and duplicate
  catalogs 96. These cover initial batch sizes, later updates, null/missing
  values, scalar and multikey paths, dotted/object/value scopes, negation,
  membership and compound index prefixes.
- 424 Stable API comparisons: 240 cursor traces, 120 counts and 64 creation
  requests with catalog byte comparisons. Hint errors compare code/name; their
  full planner diagnostics remain in the explicit pending audit.
- 12,112 count, 1,414 automatic-sort and 466 index-creation regressions pass.
  The broader 34,338 sort/secondary regressions also pass, bringing this
  candidate to 50,834 passing Python comparisons.
- Formatting, Clippy and 199 Rust tests (174 library and 25 native integration)
  pass. All 48 Node scenarios pass, including strict/non-strict sparse reads,
  counts, creation and duplicate-pattern hints. The first Node fixture expected
  streaming values from a multikey null-bound sort; both servers returned the
  buffered values. Its reference failure and corrected final assertion are
  preserved separately from production fixes.
- The retained general planner matrix now has 144 differences in 288 cases.
  All 72 sparse cases pass, fixing its former 20 sparse differences. Those 72
  remain in the unregistered matrix and are excluded from passing totals.
  Identifier competition, multikey alternatives and multiple-index trials
  remain unfinished. The six exact hint diagnostics and sixteen index-hiding
  cases also remain pending.

The regular suite adds 2,504 Python comparisons and one Node scenario. Expected
full counts are 1,151,657 Python checks including 24 separate safety cases,
683 Rust tests/doctests and 48 Node scenarios. These are registered counts, not a
new full-run result. The ongoing full run remains frozen at commit
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`, before this increment.
`automatic_sparse_observations_provenance.json` records the baselines, reference
captures, driver fixture correction and remaining planner differences.

Reference planning rules were checked against
`r8.0.38/src/mongo/db/query/planner_ixselect.cpp` and the pinned server. Full
compatibility, general automatic planning, caches, covered/intersection plans,
other index families and the remaining command/operational audits are still open.


### Explicit binary collation on reads

Find and aggregation now accept empty or explicit `locale: "simple"` collation
objects. The existing binary comparator also governs requests containing valid
collation options such as strength, normalization and numeric ordering, matching
the pinned server's treatment of the simple locale. Find rejects explicit null
and undefined; aggregation treats them as omitted. Envelope fields are parsed
in request order, and collation contents are validated before binding variables
or parsing query and pipeline expressions.

The V2 candidate passes 1,470 new differential comparisons: 414 parser cases,
84 validation-phase cases and 972 read/cursor traces. These include missing and
empty collections, Unicode strings, numeric-looking strings, regex and expression
predicates, natural and secondary hints, and initial/continuation batches.
All 199 Rust tests, formatting, Clippy and 49 Node scenarios pass. The new driver
uses both strict and non-strict Stable API requests. Parser failures currently
compare code/name; exact IDL diagnostic text remains open.

The baseline had 1,316 differences in these 1,470 comparisons. The first candidate
passed parser and read cases but retained four reversed-field error-order
mismatches. V2 fixes those by visiting envelope fields in request order. Both
candidates, captures and failures remain preserved in the evidence directory.

The retained hint diagnostic matrix now has matching code/name in all 478 cases,
including the formerly rejected simple-collation request. Every exact diagnostic
still differs. Typed BSON fixtures are preserved in `hint_diagnostic_cases.py`,
unregistered and excluded from passing counts. Canonical query trees, BSON debug
formatting and ambiguous-index descriptions are the next implementation work.

Regular suite registration adds 1,470 Python checks and one Node scenario.
Expected full counts are 1,153,127 Python checks including 24 separate safety
checks, 683 Rust tests/doctests and 49 Node scenarios. These totals describe the
registered suite; the ongoing full run remains frozen at the earlier
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98` commit. Nonbinary collation, exact
validation messages, the broader parser/order audit and all other tracked
compatibility gaps remain part of the full goal. Complete and inventory-audited
status remain false.

The completed targeted regression run adds 32,179 comparisons, bringing this
candidate to 33,649 passing Python comparisons. It covers existing command
variable binding, aggregation parsing and cursor boundaries, sorts, hints,
preparation/execution error phases, automatic sorted scans and sparse/Stable API
behavior. The runner accidentally repeated a lifecycle fixture already included
in `aggregate_cases`; that extra invocation hit a reference duplicate-key error.
The failed log is retained, the repeated invocation is excluded from totals, and
only the unrun suffix resumed. `read_collation_observations_provenance.json`
records the captures, source hashes and this runner correction.

### Exact hint diagnostics and byte-preserving errors

Find, aggregation and count now construct canonical query diagnostics when a
hint fails to resolve. The error includes normalized predicates, source sort and
projection, applicable batch/skip/limit and collation options. Ambiguous key
patterns describe the first two eligible catalog entries, including multikey,
sparse and unique flags. Strict API filtering still occurs before selection.
The formatter runs only on a tagged planning failure and does not alter the
executable matcher or the plan cache.

Error messages now retain bytes through context wrapping, code remapping, write
replies and BSON serialization. This preserves embedded NUL and malformed UTF-8,
including strings truncated halfway through a character. BSON and expression
value diagnostics have separate formatting rules for legacy binary values,
negative NaN, code with scope, DBPointer, numeric precision and nesting limits.

The final V6 candidate passes 478 original typed comparisons and 771 expanded
comparisons: 165 normalization, 124 byte/value, 62 option and 420 catalog cases.
The added matrices compare complete error bytes and successful cursor traces.
All 201 Rust tests, formatting, Clippy and 49 Node scenarios pass. The broader
Python regression run passes 40,736 comparisons, including the six earlier
exact hidden-index cases. This candidate has 41,985 passing Python comparisons.
Regressions cover source projections and cardinality, count plans, cursor-error
phases and limits, write truncation and rollback, automatic/sparse index choices,
Stable API filtering, group initializer remapping and explicit binary collation.

The expanded baseline had 42 normalization, five value-format, eleven option and
210 catalog differences. The initial expanded runner stopped before comparisons
because the driver's client constructor rejects `surrogateescape`; passing
explicit command codec options fixes that setup while preserving raw bytes.
V3 exposed unique-index description field order. V5 passed the expanded matrix
but the original matrix caught one regression: empty `$nin` retains its explicit
NOT node, while NOR over an empty membership simplifies to true. V6 preserves
that distinction. Each failed run, candidate snapshot and corrected result is
retained separately in `hint_diagnostic_observations_provenance.json`.

Registration adds 1,255 Python comparisons and two Rust tests. Expected full
counts become 1,154,382 Python checks including 24 separate safety checks,
685 Rust tests/doctests and 49 Node scenarios. These are suite counts, not a new
full-run result. The ongoing full run remains frozen at commit
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`. General planner competition,
nonbinary collation, remaining command/operator/protocol and operational work,
and the complete canonicalization/error-order/resource audits remain open.
Complete and inventory-audited status remain false.

### Distinct reads, typed index values and response bounds

The `distinct` command now supports natural and identifier scans, explicit
secondary hints and eligible automatic secondary scans. Empty queries choose
the shortest eligible leading-field index. Covered reads reconstruct a BSON
component from the live document and its encoded index tuple, preserving numeric
types without changing the stored index format. The same key traversal still
drives insertion, deletion and multikey metadata.

Natural and covered reads use separate extraction paths. Natural scans omit
missing fields and empty arrays. Covered index values retain null for missing
fields and undefined for empty arrays, and expand a nested array index value
once more. Numeric path components select exact array positions; other
components visit child objects without recursively flattening nested arrays.
The final set uses BSON ordering and numeric equality while retaining the first
representation observed by the selected executor.

Command parsing includes the tested namespace/UUID errors, required key,
query/hint/collation options, help and validation precedence. `distinct` is
excluded from Stable API 1, matching the reference. Positive `maxTimeMS` values
start a deadline checked between scan steps; yielding, interruption inside
expensive operations and complete deadline behavior remain unfinished.

Both size checks are implemented. The approximate unique-element budget counts
the original element names. The final check includes the shared OP_MSG buffer
framing used by the reference before it appends `ok` and the outer BSON
terminator. Thirty-two boundary cases verify both error codes, execution
context and the exact successful response bytes.

The V3 candidate passes 2,565 new Python comparisons: 221 command cases, 1,584
index cases, 32 numeric-update scenarios, 168 dotted-path cases, 528 validation
cases and 32 response-size cases. It also passes 24,687 shared-index regression comparisons,
for 27,252 passing Python comparisons on this candidate. All 202 Rust tests,
formatting, Clippy and 50 Node scenarios pass. The native path test retains
168 captured BSON fixtures; the driver test exercises the collection API,
hints, typed values, deadlines and Stable API exclusion.

The old candidate fails all 1,837 baseline scenarios with CommandNotFound.
V1 passes the indexed and numeric-update matrices but exposes five diagnostic,
ten nested-array, 160 validation/help and one response-limit differences. V2
stops at Clippy because a test module precedes production items. V3 corrects
these issues and passes the fourteen additional size-boundary cases. Captures,
failed runs, source snapshots and binary hashes remain separate in
`distinct_observations_provenance.json` and the external evidence record.

Registration adds 2,565 Python comparisons, one Rust fixture test and one Node
scenario. Expected full counts become 1,156,947 Python checks including the
24 separate safety checks, 686 Rust tests/doctests and 50 Node scenarios. These
are expected suite counts, not a full-run result for this candidate. The ongoing
full run remains frozen at `5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`.

Distinct remains partial. General competing-index trials/cache behavior,
index-value skipping, explain, nonbinary collation, other index families,
views/time series, sessions/transactions, authorization, distributed execution
and complete namespace, option, legacy-BSON and resource audits remain open.
The complete MongoDB 8.0 goal remains active; complete and inventory-audited
status remain false.

### Distinct query plans and constant-false expressions

Distinct now distinguishes exact count bounds from covered distinct bounds.
Null predicates that require document filtering use FETCH, preserving the
difference between absent and explicitly null values. Automatic fallback reads
can use an index whose fields do not include the distinct key. Competing bounded
secondary indexes and multikey bound alternatives use the existing cold trial
executor, including its work budget, buffered results and tie ranking. Eligible
indexed OR branches execute in catalog tag order and deduplicate record locators.

Constant-false `$expr` match nodes retain their expression representation after
optimization. This preserves canonical diagnostics and evaluation order when an
earlier sibling can fail. Constant-true match expressions still simplify away.
The change applies to find, count, aggregate and distinct; 56 captured BSON
fixtures also check the native diagnostic formatter.

The V2 candidate passes 16,320 distinct query comparisons across four document
layouts, ten index catalogs, three output paths, four hint choices and 34 query
forms. It also passes 1,120 cross-command constant-expression comparisons,
203 Rust tests (178 library and 25 integration), formatting, Clippy and 50 Node
scenarios. It also passes 57,652 shared-code regression comparisons, for
75,092 passing Python comparisons on this candidate. Regression totals count
executed checks, including overlapping parent/child selections. The evidence
record retains each selected function's result separately.

The initial query baseline had 89 differences: 24 constant-expression
diagnostics, 58 FETCH/null results and seven numeric representation choices.
V1 resolves those cases but exposes two competing-index choices that retain a
different numeric BSON type. V2 runs the competing fallback plans through the
trial executor and passes the matrix. The constant-expression baseline has
176 diagnostic and 88 evaluation differences. An earlier version of that test
also compared cursor-envelope field ordering; the corrected test canonicalizes
only the envelope and preserves each user document's raw BSON. Original and
corrected captures, failed candidates and source snapshots remain separate in
`distinct_query_observations_provenance.json` and the external evidence record.

Registration adds 17,440 Python comparisons and one Rust fixture test. Expected
full counts become 1,174,387 Python checks including 24 separate safety checks,
687 Rust tests/doctests and 50 Node scenarios. These are suite counts, not a
full-run result for this candidate. The ongoing full run remains frozen at
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`.

General competing plans, identifier competition, additional OR alternatives,
cache behavior, distinct index skipping and explain remain unfinished. Other
collations/index families, sessions, transactions, authorization, distributed
execution, complete interruption and namespace/options/error/resource audits
remain open. Distinct stays partial; complete and inventory-audited status
remain false.

### Atomic findAndModify and update command bindings

The adapter now implements `findAndModify` and `findandmodify` over the existing
query, update and projection engines. Selection, index maintenance, mutation
and old/new image capture occur in one storage transaction. Projection execution
uses that captured image after commit: its runtime errors retain the write,
as MongoDB does. Projection preparation occurs only for an existing collection.
Upsert collection creation precedes semantic parsing and survives later errors.
Strict Stable API 1 rejects the lowercase alias before any mutation.

Selection covers natural and identifier scans, explicit secondary hints,
eligible automatic ordinary indexes, competing indexed bounds and blocking
top-one sorts. Unique-key errors include the namespace, index, key pattern and
incoming typed BSON key value. The error envelope retains those details across
execution contexts and includes them in its size bound. Planner context remains
attached at most once.

Update batches also accept command-level `let`. Statements bind variables from
the command's expression context after any upsert collection creation. Binding
errors follow ordered/unordered batch handling. Shared diagnostics now retain
the undefined variable name, invalid-name details, command-binding context and
the appropriate projection-stage prefix. Replacement and modifier updates use
their distinct immutable-identifier messages.

The focused suite adds 6,157 Python comparisons: 296 command cases, 94 write-phase
cases, 5,184 selection cases, 156 projection/diagnostic/typed-duplicate cases,
60 actual BSON field permutations, 312 update-binding cases and 55 binding-error
context cases. A native concurrency test checks 128 increments across eight
threads and verifies that each command receives its own committed image. A new
Node scenario covers the driver helpers, projection, upserts, sorted selection,
pipeline bindings, rollback, strict API and concurrent increments.

The initial selection test incorrectly required the same physical choice among
unordered matches and equal sort keys. Its 570 differences comprised 192 legal
choices and 378 diagnostic differences. The corrected oracle derives matches
from the reference, independently checks the controlled fixtures' sort ties,
and obtains an exact reference image and post-write state for every allowed
choice. Explicit reverse-natural reads must agree with each engine's physical
order. Raw replies, stored rows, allowed outcomes and the original failures are
retained. Update comparison canonicalizes only command-envelope field order;
nested write errors and user BSON remain exact. A regression runner initially
scheduled its cold-clock check after timestamp-generating tests; the corrected
runner executes it first on fresh servers. Both runs remain available.

The final V5 candidate passes all 6,157 focused checks and 28,598 shared-code
regression comparisons, for 34,755 passing Python comparisons. Regression counts
describe executions, including overlapping parent/child selections. All 204 Rust
tests (179 library and 25 integration), formatting, Clippy and 51 Node scenarios
pass. Its binary SHA-256 is
`dbe39cfc8a140c105ba133fa13d745efb0a9e5d9c09cfc481e151063489acb32`.
The source snapshots, original failed candidates and corrected test evidence are
recorded in `find_modify_observations_provenance.json` and the external evidence
manifest. This is a validated increment, not a full compatibility result.

Registration adds 6,157 Python comparisons, one Rust test and one Node scenario.
Expected full counts become 1,180,544 Python checks including 24 safety checks,
688 Rust tests/doctests and 51 Node scenarios. They describe the registered suite;
the ongoing older full run remains frozen at
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`.

General planner competition, OR alternatives, cache behavior, explain, complete
interrupt/yield behavior, remaining operators/options, namespace and resource
audits, other collations/index families, validation, replicated write concerns,
sessions, transactions, authorization and distributed deployments remain open.
The command stays partial; complete and inventory-audited status remain false.

## Increment: MongoDB 8.0 bulk writes

`bulkWrite` now executes mixed insert, update and delete operations across
namespaces. It validates the complete typed envelope before writes, then handles
query/update semantics per operation. Single updates and deletes share the
atomic `findAndModify` selector; multi-writes retain their tested partial-commit
behavior. Command bindings and literal operation constants share a command
context. Summaries and operation results preserve BSON types, duplicate-key
metadata, upsert identifiers and ordered/unordered stopping behavior.

All writes finish before the initial result cursor is returned. The immutable
cursor survives target collection or database removal and accepts continuation
through the existing registry. Tests establish the initial response's exact
byte boundary, getMore batching, both OP_MSG document sequences, `errorsOnly`,
unacknowledged replies and the 30 MiB result limit. Consecutive inserts into the
same namespace execute as a group before their results are charged to that
limit or serialized. An oversized error therefore retains writes within its
insert group but prevents following groups or operations from running.

The new coverage comprises 636 Python comparisons: 341 command cases, 176
write-phase cases, 51 help/constant/multi-write edge cases, 18 constant-query
cases and 50 cursor/resource cases. The final V3 candidate passes these checks,
6,157 existing find-and-modify/binding checks and 28,598 shared-code regression
comparisons: 35,391 passing Python comparisons in this increment. Regression
counts describe executions, including overlapping parent/child selections.
Formatting, Clippy, 204 Rust tests (179 library and 25 integration), and all
52 Node scenarios pass. The Node client bulk-write test exercises mixed
namespaces, operation result maps, replacements, upserts and partial failures.
The candidate binary SHA-256 is
`9157b72bc39ebced242db15796abdfe080147b85e5ce25d35d874c2356efae84`.

Original failed candidates and raw observations remain retained. An initial
reference probe failed in PyMongo's malformed-command handling; raw OP_MSG
removed that client-side obstruction without dropping cases. A resource fixture
initially exceeded the index-key-pattern limit during setup, before bulkWrite
ran. Its corrected setup puts the large field name inside an indexed value.
The failed fixture, failure log and both source versions remain preserved.
Candidate V1's diagnostic/binding differences and V2's eight result-limit
failures are retained alongside the passing evidence. Cursor normalization
changes only envelope field order and the nonzero cursor token; operation
results and user BSON remain intact. Large raw replies are stored losslessly
with compression and verified hashes.

Registration raises the expected full suite to 1,181,180 Python checks including
24 safety checks, 688 Rust tests/doctests and 52 Node scenarios. These are suite
counts, not a full-pass claim. The older full run remains frozen at
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`. Multi-write hints, general planning,
remaining namespace/command options, full error/resource audits, other operators
and collations, validation, sessions, retryable writes, transactions, security
and distributed deployments remain open. `bulkWrite` stays partial; complete
and inventory-audited status remain false.

## Indexed multi-writes and write-stage revalidation

`bulkWrite` multi-updates and multi-deletes now accept natural, identifier and
supported ordinary secondary hints. Eligible automatic index plans and cold
trials share the existing read planner. Cursors retain scan positions across
commits. Scalar index scans evaluate their fetch predicate before the update
stage checks its history of records whose indexed keys changed; multikey scans
also retain their scan-level deduplication. This prevents a moving index key
from updating a document twice. Trial results keep bounded, spillable record
identities. Later transactions refetch those incarnations and recheck the full
predicate, skipping deleted or recreated records. Collection and selected-index
replacement invalidate the cursor.

Updates commit one selected document at a time. Deletes retain the existing
batch, byte, yield and drain behavior, including predicate rechecks and earlier
commits after a later failure. Arithmetic errors now identify the operation,
field, identifier and BSON type. Pipeline computed fields evaluate in
specification order while preserving their output positions in the document.

The increment adds 1,412 Python checks: 432 hint/partial-failure cases, 672
indexed-scan cases, 204 arithmetic/error-order cases and 104 delete resource
cases. The scan matrix covers ascending and descending, compound, multikey and
sparse indexes, competing plans, key movement, no-ops and partial errors.
Natural order is engine-specific under the
[MongoDB contract](https://www.mongodb.com/docs/v8.0/reference/method/cursor.sort/#return-in-natural-order).
For all 168 explicitly natural cases per engine, the test reads that engine's
pre-write order and replays it on MongoDB, checking the entire operation reply
and stored BSON against that replay. The original test's 55 differences remain
recorded: 19 from assuming equal physical order and 36 genuine diagnostic or
expression-order differences. No cases were removed. The original reference
captures, failed comparisons and corrected oracle captures are retained.
The first evidence verifier also caught 53 memory-error message differences
that the initial delete resource tests, inherited from code/count assertions,
did not check. Candidate V4 corrects the `$map` message, and those tests now
compare complete operation replies. The failed verifier and V3 wire captures
remain retained; the full increment validation was rerun on V4.

Final candidate V4 passes all 1,412 new checks, 636 existing bulk-write checks,
6,157 find-and-modify/binding checks, 28,598 shared regressions and 15,696 numeric
and delete regressions: 52,499 passing Python executions, including overlapping
parent/child selections. Formatting, Clippy, 207 Rust tests (182 library and 25
integration), and all 52 Node scenarios pass. Three new native tests interleave
writes with cursor transactions and verify live-row refetch, incarnation checks,
indexed-key deduplication and collection/index replacement. The Node bulk-write
scenario now exercises hinted updates/deletes and unordered hint failures.
Candidate SHA-256:
`1153a31fa4f9cd389b7c8083974369cd2213ef9cbd6162d73de0ee6df0260fa9`.
Evidence and comparison rules are recorded in
`tests/mongodb/multi_write_observations_provenance.json`.

The registered suite now expects 1,182,592 Python checks including 24 safety
checks, 691 Rust tests/doctests and 52 Node scenarios. This is not a full-suite
pass. The older full run remains frozen at
`5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`. Standalone update/delete hints,
remaining planner alternatives, interruption/cache/explain behavior, complete
option/error/resource audits and the deployment gaps remain open. `bulkWrite`
stays partial; complete support and inventory-audited status remain false.

## Ordinary update/delete planning and statement options

Ordinary `update` and `delete` now use the shared index-aware write selector and
persistent multi-write cursor. They accept index-name/key and natural hints;
single updates accept sort, pipeline constants and binary collation; deletes
accept command variables. Multi-updates retain record-identity tracking when
indexed keys move. Single and multi-deletes retain staged transaction boundaries,
predicate rechecks and earlier commits after a later failure. Ordinary write
errors retain their bare execution messages rather than the bulk executor prefix.

A dedicated statement parser validates every batch entry before writes begin,
including nullable objects, strict booleans, array filters, custom delete limits
and API-strict sort rejection. Query/update semantics remain per-statement
errors. `multi:true` combined with sort fails when that statement is reached,
after earlier writes, and deferred pipeline-envelope errors keep their existing
serialization phase. The tests compare full replies, stored BSON and collection
creation through both ordered and unordered batches.

The increment adds 1,652 comparisons: 432 hint cases, 548 option/phase cases and
672 indexed-scan cases. The independently checked baseline had 388, 468 and 522
differences respectively. Every explicitly natural scan is compared to MongoDB
replaying the tested engine's observed order. Two original option cases used
generated upsert identifiers; the corrected fixtures specify `_id:9`. Independent
verification checks all 548 original observations after that identifier-only
normalization. The original captures and failed comparisons remain retained.
Candidate V3 passed the hint and scan matrices and exposed 48 remaining message
differences; V4 corrects those messages. No cases were dropped.

Candidate V4 passes 57,164 Python executions: 1,652 new checks, 2,048 existing
bulk-write checks, 6,157 find-and-modify/binding checks, 28,598 shared update
regressions, 15,696 numeric/delete checks and 3,013 read-side checks. These counts
include overlapping selections. Formatting, Clippy, 207 Rust tests and all 53
Node scenarios pass. The new Node scenario exercises ordinary sorted and hinted
updates, moving index keys, hinted deletes, command variables, replacement,
upsert and unordered partial failures through the official driver.
Candidate SHA-256:
`3279b98302827ecf44b152e16093222f895d018bb1d0cf1ae7f0d76ea6283cd9`.
Evidence is recorded in `tests/mongodb/statement_write_observations_provenance.json`.

The registered suite expects 1,184,244 Python checks including 24 safety checks,
691 Rust tests/doctests and 53 Node scenarios. This is not a current full-suite
pass. The older frozen full run at `5b83b9a1a007bc1343c0adb6f67a67aadbe25c98`
has now completed and independently verified 1,147,739 Python comparisons,
682 Rust tests/doctests and 46 Node scenarios. Its binary and results are separate
from this candidate.

Update, delete and bulk-write status remains partial. Nonbinary collation,
remaining command/statement envelopes and diagnostic metadata, other planner
alternatives, cache/explain, interruption, resource/concurrency auditing,
sessions, transactions, security and distributed deployment remain open.
Complete support and inventory-audited status remain false.

## Ordinary write envelopes and acknowledgments

Insert, update and delete now share command-envelope validation before write
concern extraction. The parser preserves wire-field error order, nullable batch
entries and defaults, strict boolean options, numeric validation-bypass flags,
required fields, parsed batch counts and Stable API exclusions. All statement
shapes are checked before writes begin; later execution errors retain their
ordered/unordered commit behavior.

Local write concern parsing accepts the reference's numeric coercions, default
and majority modes, tag documents, journal/fsync flags and timeout parsing. It
rejects replica-only counts and named modes with the standalone server's errors.
Storage commits already use synchronous durability. Unacknowledged commands
execute normally and omit counts, upsert information and per-write errors;
journal/fsync requests still return acknowledgment. Command-level errors retain
their original timing. Other command families still use their existing write
concern path and require a separate audit; this increment does not establish
replica-set or transaction support.

Duplicate-key write errors now preserve BSON `keyPattern` and `keyValue`, and
nested error sizing includes those fields. Response-size checks still occur
after batch execution. Validation bypass is accepted for collections without
validators; collection validation itself remains unimplemented. Replacement
multi-update, invalid identifier and Stable API diagnostic messages were corrected
from independent reference observations.

The candidate is `mako-mongodb-write-envelope-v4`, SHA-256
`54a758dbf0e0c5dc76efc080e9dadd61409c80fcc13b4b3596e23774329a5d27`.
It passes 1,424 new comparisons: 248 write envelopes, 414 validation/coercion
cases, 360 update/delete acknowledgments, 114 insert envelopes, 216 Stable API
and insert failures, and 72 large-response cases. The preceding committed build
had 1,188 differences across these cases. Final raw replies, stored BSON,
collection names and large reply/metadata digests were independently checked
against the original MongoDB 8.0.38 captures. All 24 initial duplicate-resource
observations remain in the expanded 48-case matrix.

The first candidate retained 50 exact-message mismatches. The second passed
1,136 cases and exposed another 41 Stable API/identifier-message mismatches in
the added control matrix. The third candidate passed the new cases and broad selections but the existing
identifier-depth regression caught metadata sizing incorrectly applying the user
document depth limit. The fourth candidate uses the existing reply depth allowance
for metadata sizing; wire input limits remain enforced. The prior Mako-only safety
case for a known reference crash now also checks complete typed duplicate-key
metadata. All candidates and failures are preserved. The final candidate passes 42349 Python test executions including existing
write, storage, identifier, timestamp, bulk and findAndModify selections;
these counts include overlapping tests. Formatting, Clippy, 207 Rust tests and
54 official Node driver scenarios pass. Evidence is recorded in
`tests/mongodb/write_envelope_observations_provenance.json`.

The registered suite now expects 1,185,668 Python checks including 24 separate
safety checks, 691 Rust tests/doctests and 54 Node scenarios. These expected totals
are not a full-suite pass for this candidate. The full run on commit
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` uses a private frozen runtime. The
latest previously verified full pass remains the older find-error checkpoint.
The command inventory remains 22 partial and 138 pending, with completion and
inventory-audit flags false. Namespace, statement identifiers, remaining generic
options, provenance, validators, sessions, transactions, replicated concerns and
the wider compatibility audit remain open.

## Shared write concerns and provenance

`findAndModify` and `bulkWrite` now use the ordinary write commands' local
write-concern parser. Their validation order remains command specific:
find-and-modify checks the optional concern object's shape during envelope
parsing, then parses its contents before combined update/remove options and
pipeline stage names. Bulk write checks required fields, namespace syntax,
operation namespace indexes and the admin database before concern contents.
Unacknowledged find-and-modify retains its normal raw command result; bulk
write acknowledges journal/fsync requests even when `w` is zero.

All five write commands accept MongoDB's five declared provenance values and
nullable defaults. Invalid values retain BSON type errors or the exact enum
error, including embedded NUL and non-ASCII bytes. These labels do not change
local synchronous durability or provide replicated acknowledgment.

Independent MongoDB 8.0.38 observations cover 892 new comparisons: 180 shared
concerns, 256 concern/envelope precedence cases, 360 provenance/coercion cases
and 96 combined option and namespace ordering cases. The preceding committed
binary had 668 differences. Every final reference observation matches its
independent pre-change capture; complete replies, stored BSON and collection
names are compared. No cases were removed.

Candidate `mako-mongodb-shared-concern-v1`, SHA-256
`df98c761b11896d894ad5386f671b4112660759119a0d88fe7331d14baa2455c`,
passes all 892 new checks and 8,217 selected existing checks (9,109 Python test
executions total), formatting, Clippy, 207 Rust tests and all 55 Node driver
scenarios. The new Node scenario covers concern provenance, errors and
acknowledgment through the official driver. Evidence is recorded in
`tests/mongodb/shared_concern_observations_provenance.json`.

The registered suite expects 1,186,560 Python checks including 24 separate
safety checks, 691 Rust tests/doctests and 55 Node scenarios. These totals are
not a full-suite pass for this candidate. The separate full run on commit
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains in progress with a frozen
runtime. The inventory remains 22 partial commands and 138 pending; completion
and inventory-audit flags remain false. Collection/index lifecycle commands
still need their write-concern parsing audited. Sessions, transactions,
replicated concerns, validators, cancellation, remaining generic options and
the wider command/semantic audit remain open.

## Collection and index write concerns

Create, drop, dropDatabase, renameCollection, createIndexes and dropIndexes now
use the shared local write-concern parser, including majority mode, numeric
coercions, journal/fsync options, timeouts and provenance. Raw `w: 0` commands
retain their normal collection/index result documents. IDL envelope validation
precedes concern extraction; operation constraints such as an empty index batch,
standalone commit quorum and rename namespace checks follow it. Required fields,
nullable index entries, selector types and unknown-field diagnostics follow the
observed command-specific order.

Rename now distinguishes a missing database from a missing source collection.
An opened database remains present after its last collection is dropped or moved,
until dropDatabase or restart. Runtime catalog tracking shares the storage
transaction lock and applies changes only after commit. It adds no persistent
format. Existing collections establish presence after reopening. Reference
restart captures and a native regression cover empty, populated, explicitly
dropped and cross-database rename states, including rollback of catalog changes.
Missing index keys and namespaces also retain the reference's diagnostic text.

Independent MongoDB 8.0.38 captures cover 972 new comparisons: 360 concerns,
504 concern/envelope precedence cases, 88 combined invalid-field and namespace
cases, and 20 rename catalog cases. The prior committed build had 919 differences.
The candidate matches all original reference observations, including complete
replies, stored BSON, collection names and index specifications. Eight further
observations check rename behavior across restart. No cases were removed.

Candidate `mako-mongodb-ddl-concern-v3`, SHA-256
`e552a817c197b18369c148a6ef59ffe9d93f1ecc5b5f0c3e85eac7d9dbf77d3f`,
passes 7,917 Python test executions, formatting, Clippy, 208 Rust tests
and all 56 Node driver scenarios. The new driver scenario exercises collection
creation, index creation/removal, rename provenance, successful drops and
rejected drops that preserve the collection. Two earlier source snapshots
failed compilation while the runtime catalog borrow lifetime was being resolved;
both logs and snapshots are retained. The first compiled candidate passes the
new comparisons. Evidence is recorded in
`tests/mongodb/ddl_concern_observations_provenance.json`.

The registered suite expects 1,187,532 Python checks including 24 separate
safety checks, 692 Rust tests/doctests and 56 Node scenarios. These are expected
totals, not a full-suite pass for this candidate. The separate full run on
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active. The command inventory
remains 22 partial and 138 pending, with completion and inventory-audit flags
false. Remaining generic options, namespace/BSON edge cases, deadline handling,
UUID checks, collection options, specialized collections/indexes, concurrent
catalog operations, authentication, sessions, transactions and replicated
catalog operations remain open.


### Database discovery and physical size estimates

`listDatabases` now discovers active local catalog databases with `nameOnly`,
metadata filters, `$expr`, no-auth `authorizedDatabases`, help, deadlines and
validated local read options. Empty collections keep their database visible;
dropping the last collection removes it from discovery. Generation-aware scans
preserve this behavior across database recreation, rollback and restart without
retaining an unbounded STO transaction read set.

Full listings measure current RocksDB SST ranges through the existing native
adapter. Measurements include active catalog/data/index records and STO key
versions, account for compression and block layout, and exclude shared WAL and
unflushed memtables. They can be zero before flushing and change during native
flush/compaction. Name-only requests skip measurement. The response uses BSON
Int64 sizes, sums only matched databases and reports truncated MiB totals.
No per-database WiredTiger sizes or server-owned databases are synthesized.

The frozen V4 executable SHA-256 is
`3b6ab45f2ba3115cf0a17cb5d67e208236db9f424796e9f0316fd0b41230bee5`.
Container validation passed 9,850 Python executions (356 new comparisons and
9,494 shared query/catalog regressions), 209 MongoDB adapter Rust tests
(183 library and 26 wire/server/storage), 51 storage-dependency tests with all
features, and 57 Node scenarios across 54 driver files. Formatting, Clippy and
the executable build passed. The storage tests cover flushed/reopened physical
ranges, table isolation, retained native leases and listing rollback/restart.

Independent reference captures retain raw replies and normalize only physical
byte measurements and unspecified database-array order for cross-engine
comparison. Numeric size filters are checked against each engine's own measured
metadata. The baseline lacked 235 of the initial 236 comparisons. Follow-up
probes exposed and fixed 35 read-envelope/deadline differences and three nested
field diagnostics. A first build lint failure, the initial regex mismatches and
a corrected PyMongo test API call remain preserved with their executed inputs.
See `tests/mongodb/database_listing_observations_provenance.json` and the
external `database-listing-verified-evidence-v1.json` receipt.

The registered suite now expects 1,187,888 Python checks including 24 safety
checks, 693 Rust tests/doctests and 57 Node scenarios. These expected totals are
not a new full-suite pass. The separately frozen full run on
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active. The command inventory
is 23 partial and 137 pending, with both completion/audit flags false.
`listDatabases` still needs authorization, sessions, replicated/sharded discovery,
server-owned metadata databases, remaining generic/internal options, exact
oversized-reply diagnostics and the complete concurrency/resource audit.


### Local database statistics

Added `dbStats` and its `dbstats` alias over active catalog generations. The
command streams stored BSON to compute exact logical sizes and object counts,
counts collections and indexes, and samples native document/index SST ranges.
`scale`, `freeStorage`, help, local read options, deadlines and Stable API
strict rejection match the registered MongoDB 8.0.38 cases. Read-option and
deadline parsing now lives in `read_metadata.rs` and is shared with discovery.

Physical sizes include the corresponding record/index support metadata and STO
versions. Shared catalog records, WAL and unflushed memtables are excluded.
Immutable SST files reserve no reusable free space to individual collections or
indexes, so optional per-database free-storage fields are zero. Compaction
returns obsolete files to the shared filesystem. The filesystem measurements
use rustix 1.1.5's safe `statvfs` wrapper at the actual database root. This adds
no unsafe code or new native ABI definitions. Missing databases report zero
filesystem sizes; opened empty databases retain filesystem measurements until
`dropDatabase` or restart.

Independent reference probes exposed Decimal128 ties-to-even scale conversion
and the existing-database double conversion of `scaleFactor`, including Int64
rounding/overflow boundaries. The initial baseline differed on 384 of 388
comparisons; the four unchanged-catalog checks already passed. All reference
replies, baseline failures and the corrected baseline test assertion are
preserved. Numeric document sizes, averages, counts, field types and errors are
compared exactly; physical measurements are validated independently and retain
raw values before normalization.

The frozen V1 executable SHA-256 is
`96a989dad08496c59a24b8eedd64c675057947b14993ace74712e0d36c67b9d6`.
Container validation passed 862 Python checks: 500 new statistics comparisons,
356 database-discovery regressions and six independent filesystem observations
against `os.statvfs`. It also passed 210 adapter Rust tests, 20 STO tests with
all features, the native RocksDB physical-range check, and 58 Node scenarios
across 55 driver files. The Node checks include `Db.stats`. Formatting, Clippy
and the executable build passed. Native tests cover rollback, read-only storage
positions, deadlines, flush/reopen, database epochs and empty runtime databases.
See `tests/mongodb/database_stats_observations_provenance.json` and the external
`database-stats-verified-evidence-v1.json` receipt.

The registered suite now expects 1,188,388 Python checks including 24 safety
checks, 694 Rust tests/doctests and 58 Node scenarios. These are expected totals,
not a new full-suite pass. The older frozen full run at
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` is still active. The inventory has
24 partial and 136 pending commands, with completion and audit flags false.
Remaining statistics work includes authorization, sessions, distributed state,
views/specialized collections, server-owned metadata, remaining read options and
raw names, validation-order coverage and the full resource/concurrency audit.


## Increment: local collection statistics

`collStats` and `collstats` now return exact document counts, uncompressed BSON
sizes, integer average object sizes, per-index physical estimates and unfinished
index names from the active catalog generation. Missing collections produce the
reference's zero-valued field set. The request parser implements positive Int32
scale saturation, floating-point truncation, Decimal128 ties-to-even conversion,
strict boolean options, validation-level enum checking, local read options,
help, namespaces and Stable API strict rejection in the observed phase order.
`verbose` and `numericOnly` select optional storage-engine custom fields; Mako
currently emits common numeric counters, empty `indexDetails` and no WiredTiger
output. These engine-specific diagnostics are not fabricated.

Collection statistics use native read-only scans without retaining a read set,
materializing all documents, mutating the catalog or advancing the storage log.
The scan holds the existing local store gate. `waitForLock: false` returns the
namespace-only reply when that gate is busy; waiting requests check their
deadline while acquiring it. Data and index SST ranges include their support
records and STO versions, and exclude shared catalog records, WAL and memtables.
Immutable SSTs reserve no reusable allocation per namespace, so free storage is
zero. These physical values can change during background flush/compaction and
are not MVCC snapshot measurements. Logical sizes and scaled totals use the
reference's integer division and BSON numeric representations.

The independent MongoDB 8.0.38 capture contains 476 initial replies. A second
reference run reproduced them and added 199 validation-order/name/lock-option
cases; the old executable differed on all 675 command cases, while four
unchanged-catalog checks already passed. The final executable passed 847 new
comparisons: 480 basic/state checks, 199 option/phase checks and 168 lifecycle
checks. Lifecycle coverage includes growth, shrinkage, large identifiers,
index creation/removal, cross-database rename, drops and recreation. Exact raw
BSON replies and stored-row hashes are retained before engine-specific
normalization. Native tests additionally cover rollback, actual disk flush,
reopen, stale database generations, read-only log positions, contention and
deadlines. Full concurrent index-build and resource audits remain open.

The frozen V2 executable SHA-256 is
`2ae903cd19ae4b20f0eeabb545748da3b2ef8fa036977e0b5a8e0c3e51a29848`.
Container validation passed 1,703 Python comparisons (847 new plus 856 database
statistics/discovery regressions), 211 adapter Rust tests and 59 Node scenarios
across 56 driver files. Formatting, Clippy and the executable build passed.
The initial build's checked-division lint failure and its source snapshot are
preserved. See `tests/mongodb/collection_stats_observations_provenance.json` and
`collection-stats-verified-evidence-v1.json` in the external artifact directory.

Registered expectations are now 1,189,235 Python checks including 24 safety
checks, 695 Rust tests/doctests and 59 Node scenarios. These are not a new full
suite pass. The older frozen full run at
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active. The command inventory
has 25 partial and 135 pending entries; completion and audit flags remain false.
Remaining collection-statistics work includes authorization, sessions,
distributed state, specialized/server-owned collections, raw namespace and
remaining option/order coverage, and the full concurrency/interruption/resource
audit. The original complete-compatibility goal is unchanged.


## Increment: exact and estimated dataSize ranges

`dataSize` and `datasize` now report stored BSON byte and object counts for a full
namespace, including cross-database command routing. Whole-collection scans and
inclusive-minimum/exclusive-maximum ranges support stopping after `maxSize` or
`maxObjects` is exceeded. The crossing record is included and `maxReached` is
present only when a limit caused the stop. Bounded estimates multiply the
collection's integer average size by matching entries; unbounded estimates
return the full byte total and ignore stopping limits. Missing/empty collections
omit the `estimate` field and bypass execution-time range-index checks.

Range selection requires a ready, visible, nonsparse index with a matching
ordered key prefix and no historical multikey paths. Primary and ordinary
ascending/descending compound secondary indexes are supported. Omitted key
patterns are inferred from the minimum's field names; missing bound components
receive the index direction's minimum value. Mismatched field names and overly
long bounds reproduce the observed errors. Strict IDL types, numeric/boolean
conversions, optional nulls, help, namespace checks, local read options,
deadlines, aliases and API-strict rejection follow the captured validation
phases. Specialized index families and distributed shard-key rules remain open.

The executor streams raw BSON and uses read-only index/record accesses under
the local store gate, without retaining a per-document read set or advancing
the log. A new index visitor returns raw record lengths or counts without
reconstructing BSON result keys; long-key comparisons still regenerate keys
when the existing tree representation requires it. Estimates avoid record
fetches during range counting. No persistent format or native/unsafe boundary
changed. Limited unbounded scans follow each engine's physical natural order;
that order is not required to match across implementations.

An independent MongoDB 8.0.38 probe captured 498 initial replies. A fresh
reference run reproduced those replies and added 226 phase/namespace cases and
1,023 index-eligibility/range cases. The old executable differed on all 1,747
command cases; three unchanged-catalog checks already passed. The final V1
executable passed all 1,750 baseline checks plus 168 lifecycle checks and 46
record-boundary checks. The latter include 30 exact comparisons for large
identifiers, long secondary keys, deeply nested keys and mixed scalar types,
and 16 checks against independently fetched raw natural-order sequences on
each engine. Only elapsed milliseconds are normalized in exact reply checks;
all logical sizes/counts, BSON types, optional fields and errors remain exact.
Raw replies, stored-row hashes and natural-order expectations are retained.

The frozen V1 executable SHA-256 is
`c088376eb9d9dd1fba707d6ae34652b6391b9ce4fdbfaf4b80daeb1f5564ef89`.
Container validation passed 3,667 Python checks (1,964 new plus 1,703 metadata
regressions), 212 adapter Rust tests and 60 Node scenarios across 57 driver
files. Formatting, Clippy and the executable build passed. Native checks cover
raw sizes, descending ranges, strict limit crossing, estimated totals, rollback,
restart, database epochs, unchanged applied positions and lock deadlines. See
`tests/mongodb/data_size_observations_provenance.json` and the external
`data-size-verified-evidence-v1.json` receipt.

Registered expectations are 1,191,199 Python checks including 24 safety checks,
696 Rust tests/doctests and 60 Node scenarios. These are not a new full-suite
pass. The older frozen full run at `492390926815d4fced9ef959ebbc0ea2cce9e7eb`
is still active. The inventory has 26 partial and 134 pending commands, with
completion/audit flags false. Authorization, sessions, replication/sharding,
specialized collections/indexes, nonbinary collation, remaining raw names and
options/error-context validation, and the full concurrency/resource audit remain
required under the unchanged complete-compatibility goal.

### Session metadata and cursor ownership checkpoint

The first stage-5 session increment accepts client `lsid` on implemented
commands and validates UUID subtype/length, optional user digests, internal
session fields and outer transaction flags. No-auth session identity includes
the supplied digest, or SHA-256 of the empty username when omitted. This is not
authentication support. The standalone endpoint rejects transaction requests
before document mutations, including the tested unacknowledged-write cases.

Find, aggregate, listCollections, listIndexes and bulkWrite cursors retain their
creating session. Cross-connection getMore checks missing, added and different
sessions with the captured MongoDB diagnostic codes and payloads. These checks
precede namespace and cursor Stable API checks, and rejection preserves the
cursor and its position. killCursors remains usable from another session on the
unauthenticated endpoint. Request metadata types are checked in field order;
ordinary writes, find and dataSize initialize session semantics after their
implemented IDL checks. Other command-specific validation phases still require
a full audit. Recognized but unsupported generic read options still fail rather
than silently acquiring implementations through this change.

The handshake still omits `logicalSessionTimeoutMinutes`. The existing cursor
TTL remains ten minutes. Lifecycle/cache persistence, expiration, session
start/end/refresh/kill commands, active-operation cancellation, authenticated
ownership, implicit driver negotiation, causal consistency, retryable writes,
transactions and distributed session handling remain required. These are the
next stage-5 dependencies; this checkpoint does not establish complete sessions.

Pinned MongoDB 8.0.38 captures cover 756 metadata commands, 1,274 validation-order
combinations, 496 transaction/binary/write-concern combinations, and 953 cursor
checks. Cursor checks cover seven execution/catalog paths and five session
identities. listCollections order is unspecified: tests compare the complete
catalog after sorting by name, then independently verify each server's cursor
position against its own catalog order. Only dynamic cursor IDs, catalog UUIDs,
hello deployment fields and dataSize elapsed time are normalized elsewhere.

The frozen V3 executable is `mako-mongodb-session-metadata-v3`, SHA-256
`e638363b4d005a6ca9042196744d31760dbe6ef7056e183b549fd45563d37c92`.
Container validation passed 6,797 Python checks (3,479 focused and 3,318 query,
write-envelope, dataSize and Stable API cursor regressions), 213 adapter Rust
tests (187 library, including 672 captured metadata fixtures, plus 26 native),
and all 60 Node scenarios across 57 driver files. Formatting and Clippy passed.
The initial 96 metadata phase differences and bulkWrite field-list omission
were fixed. Failed probes, harness attempts and earlier candidate captures are
preserved in `session_metadata_observations_provenance.json`; they are not counted
as passing validation. V1's source changed during its build and is not used as
final compiled-source evidence. V3 production sources remained unchanged through
final tests. Two Python fixtures were corrected after compilation and are bound
to the final focused runner's input hashes. Integration registration followed the
focused runs; imported integration helpers are unchanged.

Registered expectations are now 1,194,678 Python checks including 24 safety
checks, 697 Rust tests/doctests and 60 Node scenarios. This is not a new full-suite
pass. The frozen older full run at `492390926815d4fced9ef959ebbc0ea2cce9e7eb`
remains active. Command inventory totals remain 26 partial and 134 pending, and
completion/audit flags remain false under the complete-compatibility goal.

### Stage 5 prerequisite: ordinary TTL expiration (2026-12-03)

Session persistence requires `config.system.sessions` and its `lsidTTLIndex`.
The adapter previously rejected `expireAfterSeconds`, so ordinary TTL indexes
were implemented before the session cache. This is a dependency checkpoint;
session lifecycle and negotiation remain incomplete.

Ordinary single-field indexes now normalize numeric TTL durations using MongoDB
8.0.38's conversions, retain the normalized duration across restart, reject
invalid durations and compound TTL definitions, and detect conflicting durations
on existing indexes. Captured fixtures check full error payloads, including the
special `_id`-index validation order. Hashed and other unsupported index families
remain unsupported.

The maintenance worker starts expiration passes every sixty seconds. Each call
reads one catalog entry or deletes a bounded batch through the date index.
Collection generations, database epochs, index identities and build readiness are
checked again after yielding. Date bounds include the cutoff and exclude other
BSON types. Multikey records are deduplicated before deletion. Hidden and sparse
TTL indexes participate. Record removal updates every secondary index, the
identifier index and record identity in the same native transaction. A pass
rotates indexes after a document or time allowance and revisits unfinished work.
Storage errors abandon the pass, log the error and retry on the next interval;
they do not stop cursor or dropped-collection cleanup. The maintenance thread
uses the same stack allowance as command workers for deep BSON.

The frozen candidate is `mako-mongodb-ttl-v1`, SHA-256
`d53cc1e52ed6f50efcdb29596037cc833e09bd9feab24f8655289d4f37bb3555`.
Its 317 recorded build inputs remained unchanged through validation. Container
checks passed 512 Python comparisons: 220 TTL definitions, 24 conflicts, 15
background-expiration checks and 253 ordinary createIndexes regressions. All
219 adapter Rust tests passed (193 library, including 192 captured TTL fixtures,
plus 26 native integration tests), as did formatting and Clippy. Native checks
cover rollback, restart, exact cutoff, date arrays, non-date values, nested paths,
byte/document batch bounds, collection/index replacement, unique-key reuse and
deep identifiers/secondary values. Live PyMongo checks verify eventual expiration
against MongoDB 8.0.38 and reuse of unique keys after deletion.

The first focused runner treated top-level listIndexes reply field order as a
contract and failed. It is preserved. The corrected test compares the envelope
fields without imposing their order while keeping every index definition's BSON
bytes exact; both definition/conflict suites then passed. Background expiration
and the ordinary index regressions already passed in the first run and were not
repeated. Conflict error codes are compared, but general conflict diagnostic
wording remains a gap. Evidence is indexed in
`tests/mongodb/ttl_index_observations_provenance.json`.

Remaining TTL work includes collMod duration changes, partial/time-series/clustered
TTL, monitor parameters and metrics, suppression for standalone servers with
replica-set metadata, distributed execution, corruption isolation across indexes,
and the complete validation/resource/concurrency audit. Next session work is the
persistent cache, start/end/refresh/kill commands and operation/cursor expiration;
the handshake still omits `logicalSessionTimeoutMinutes`. A separate pinned
435-command session lifecycle capture is available for that work.

Registered expectations are 1,194,937 Python checks including 24 safety checks,
703 Rust tests/doctests and 60 Node scenarios. These are coverage expectations,
not a new full-suite pass. The older frozen full run at
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active. Command inventory counts
remain 26 partial and 134 pending; complete and inventory-audit flags remain false.

### Stage 5: session cache persistence and lifecycle (2026-12-03)

`startSession`, `endSessions` and `refreshSessions` now maintain local logical
sessions. Valid session metadata vivifies the parent session at the command's
session-initialization phase, including later-failing commands. The cache keeps
recent activity, pending endings and running-operation references separately.
A refresh writes ordinary durable records to `config.system.sessions`, using the
flush time for `lastUse` and preserving other record fields. The cache creates
`lsidTTLIndex` and repairs its expiration duration through the internal catalog;
this does not implement the public `collMod` command.

Ending a session records an intent. The next refresh deletes its persistent row
and closes matching cursors. Activity before that refresh does not cancel the
ending, and clients may reuse the identifier afterward. Missing persistent rows
also expire cursors, except for sessions newly vivified during the refresh.
Explicit session cursors now follow this lifecycle instead of the ten-minute
cursor idle timeout. Cursors without sessions retain that timeout. The existing
TTL worker expires old persistent session rows through the `lastUse` index.
Running-operation references keep long operations active across cache flushes;
interrupting those operations is still pending.

A dedicated worker refreshes sessions every five minutes by default, independently
of TTL and dropped-collection cleanup. Each session write or removal uses a short
native transaction. An unordered flush continues after individual write failures,
restores pending activity when needed, and still processes endings. Refreshes
serialize without holding the activity or cursor mutex during storage work.
Deadline and shutdown checks occur between records and while waiting for a flush.
Startup options include `logicalSessionRefreshMillis`,
`localLogicalSessionTimeoutMinutes`, `maxSessions`,
`disableLogicalSessionCacheRefresh` and `enableTestCommands`.
`refreshLogicalSessionCacheNow` is available only with test commands enabled.
Default timeout and recent-cache capacity are thirty minutes and one million.
Runtime parameter commands and full startup-option equivalence remain pending.

The final frozen executable is `mako-mongodb-session-cache-v4`, SHA-256
`86c90a1618163774508de3424fb866d363234a22588ae50d790a42c025209474`.
It is byte-identical to V3, which ran the live comparisons. V4 changes only three
unit-test slice constructions requested by Clippy. Container validation passed
5,400 distinct Python checks: 348 full lifecycle-command replies, 161 session
activity/validation-phase checks, twelve persistent-cache/cursor scenarios, five
periodic-refresh scenarios, four capacity scenarios, 3,479 existing session
checks, and 1,391 affected catalog/statistics/DDL regressions. The new integrated
launcher separately passed its 530 checks using three isolated startup settings.
All 226 adapter Rust tests passed; the six cache tests passed again after the
Clippy-only test edits. Formatting and Clippy passed. No new Node run was needed
for this checkpoint; driver session negotiation remains disabled.

The 348 lifecycle fixtures preserve complete validation errors. Activity checks
compare whether a session is persisted, with raw command replies retained;
they do not claim full support for currently unsupported command options.
Generated session UUIDs, timestamps and cursor IDs are checked by type/identity
relationships rather than compared across deployments. Persistent identifiers
and TTL definitions are compared as exact BSON. Native checks also cover restart,
custom-field preservation, active-operation references, interrupted and partially
failed flushes, cache restoration, and TTL expiration followed by cursor cleanup.
Evidence and retained failed attempts are indexed in
`tests/mongodb/session_cache_observations_provenance.json`.

The first candidate had five activity-order differences, fixed before V2. The
first broad runner had one cache assertion failure without a traceback; the
isolated diagnostic passed. Its wall-clock lower bound compared microseconds to
BSON milliseconds, so the bound was corrected to millisecond precision. Subsequent
focused and registered runs passed. The original failure and captures remain
preserved. Initial compilation and Clippy failures are also retained.

The handshake still omits `logicalSessionTimeoutMinutes`. Next work is
`killSessions`, active-operation cancellation, then driver negotiation. Further
gaps include authenticated session ownership, causal consistency, retryable
writes, transactions, distributed sessions, arbitrary command validation phases,
cache/flush/cursor concurrency and resource auditing, and specialized TTL and
replica-set-state behavior. This checkpoint establishes partial lifecycle support.

Registered expectations are now 1,195,467 Python checks including 24 safety
checks, 710 Rust tests/doctests and 60 Node scenarios. These are coverage
expectations, not a new full-suite pass. The older frozen full run at
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active. Command inventory counts
are 29 partial and 131 pending. Complete and inventory-audit flags remain false.

### Stage 5: session cancellation and executing cursors (2026-12-03)

`killSessions` now interrupts current operations for the selected session
identities and closes their cursors. An empty target list matches all sessions
on this unauthenticated standalone. The command leaves persistent session records
and their `lastUse` values intact; later uses of the same identifier receive a
fresh cancellation token. Its own `lsid` is parsed but never attached, matching
the legacy command's initialization and transaction-metadata behavior.

Each command owns a cancellation token. Attached sessions register their current
tokens separately from recent cache activity. Storage waiters check cancellation
while waiting for the transaction mutex; a final check before prepare rolls back
staged mutations. Previously committed writes remain committed. Collection/index
scans, query evaluation, expression evaluation and range construction, sorting,
spill readers/writers and aggregation iteration now check cancellation. Ordinary
writes return interruption as a command error, while bulk writes retain their
executor context. Native tests verify cancellation before commit, interruption
while waiting for storage, scope cleanup, nested operations and identifier reuse.
Blocking I/O and every remaining execution loop still need a complete audit.

`getMore` now pins and owns its cursor while executing outside the registry
mutex. The registry retains its namespace, session and cancellation token.
Concurrent use returns `CursorInUse` with code 143. Both `killSessions` and
`killCursors` can interrupt a pinned cursor; direct cursor kills use code 237,
while session kills use code 11601. The first interruption reason wins. Pin
cleanup runs on success, error and unwinding. Idle cursor removal and session
matching preserve unrelated identities, including custom user digests and
cursors without sessions. Cache refresh closes ended sessions' cursors but does
not interrupt other active commands.

The frozen executable is `mako-mongodb-session-kill-v2`, SHA-256
`7fb11ba4550805d67b0680a2a684e70a81f69f268c222a8e2beda4f5140b659e`.
All 323 build inputs remained unchanged during final validation. Container checks
passed 4,803 distinct Python cases: 567 kill-command validation combinations,
210 cursor identity/reuse cases, five persistence cases, eight running-command
interruptions, four executing-cursor cases, and 4,009 existing session checks.
The integrated session launcher passed its 1,324 cases. All 228 adapter Rust tests
passed, including 435 lifecycle validation fixtures; all 60 Node driver scenarios,
formatting and Clippy passed. These results do not establish complete sessions.

Running-command comparisons preserve the full interruption error, including
command-specific executor wording. The reference's `currentOp` confirms that
its operation is running before the kill. Mako does not yet implement that
command; the test submits the long operation, verifies that its response is
pending, then requires an `Interrupted` response. Concurrent getMore tests also
require `CursorInUse`, check that an unrelated kill returns while execution
continues, and verify that the killed cursor becomes unavailable. The tests cover
sessionless cursors and confirm that killing all sessions leaves those operations
running. Persistence checks compare records byte-for-byte before and after kills.

A separate adverse concurrency probe found a remaining mismatch. While a long
`getMore` executes, Mako's global storage transaction mutex prevents session cache
refresh from writing its ending records. In the captured case, MongoDB returned
`CursorKilled` from the running getMore; Mako completed with an empty successful
batch before the refresh could proceed. The probe and both replies are preserved
and excluded from passing coverage. Resolving concurrent cache refresh during
long reads is required before session negotiation. The fix must preserve native
transaction certification, write ordering, cursor progress and rollback; deleting
cursors before the persistent ending succeeds would change failure semantics.

Initial compilation required explicit error types on two write closures. The
first source download requested a nonexistent implementation file and was
replaced with its header. The first new command-test generator mutated a shared
fixture dictionary; the corrected generator copies it. These failed attempts
remain preserved. V1 passed the original 87 kill-command captures and eight live
interruption probes before the cursor pin implementation. V2 also passed the
expanded matrices, persistence and cursor concurrency checks. Evidence is indexed
in `tests/mongodb/session_kill_observations_provenance.json`.

The handshake continues to omit `logicalSessionTimeoutMinutes`. Remaining work
includes the captured storage-lock/refresh mismatch, full cancellation coverage,
authenticated identity binding, causal consistency, retries, transactions,
distributed session handling, startup/runtime parameter equivalence and complete
validation/resource/concurrency audits. Registered expectations are now 1,196,261
Python checks including 24 safety checks, 712 Rust tests/doctests and 60 Node
scenarios. Command inventory counts are 30 partial and 130 pending. These are
coverage expectations, not a new full-suite pass. The older frozen full run at
`492390926815d4fced9ef959ebbc0ea2cce9e7eb` remains active; complete and inventory-audit
flags remain false.

### Checkpoint: native snapshot reads permit concurrent session persistence

The long-read/session-refresh mismatch captured after `843f38eea` is fixed.
Read commands now acquire an immutable committed native snapshot and release the
storage gate before evaluating expressions, sorting, grouping or copying catalog
rows. The change covers find, getMore, aggregate, count, distinct, collection and
index listings, database listings, database/collection statistics and dataSize.
It does not change write commit ordering or allow mutations through a read path.

`sto-rocksdb::Worker::begin_snapshot_read` explicitly selects this isolation mode.
Point reads, forward/reverse scans and streaming reads share the native snapshot
acquired under the database apply gate. They certify against that committed
snapshot and the checkpoint-install epoch, rather than requiring all live row
and range generations to remain unchanged. Mutations fail and poison the
transaction. Database fencing and checkpoint replacement still reject invalid
completion. Read completion returns the snapshot's applied position and neither
submits a native command nor advances the storage log. Ordinary `begin()` keeps
its existing current-version certification, phantom detection and write locks.

The MongoDB adapter retains its gate across each write transaction, including
prepare/certify/apply and catalog invalidation. Reads hold it briefly when
acquiring their native snapshot, runtime database-presence view and plan-cache
epoch. A first read after restart rechecks the persisted database epoch before
remembering an opened database, preventing a concurrent drop from being undone
in the runtime catalog. Cache access from an older epoch cannot consume, replace
or deactivate entries after a clear or DDL invalidation. Epoch invalidation is
conservative across namespaces; complete plan-cache concurrency equivalence
remains open. Cursor state advances once per read operation, without speculative
replay or exposing ordinary write conflicts to the client.

Five new native-engine tests cover immutable point/range reads across commits,
atomic multirow visibility, concurrent writer progress before read completion,
all mutation entry points, poisoned-transaction rejection, database fencing,
checkpoint replacement and old-generation file retention. Four adapter tests
cover a paused reader with a committing writer, database-presence/drop races,
read-path mutation rejection and stale plan-cache access. The unchanged native
certification tests still exercise ordinary conflicts and phantom rejection.

Ten new live scenarios compare against MongoDB 8.0.38. Ending a running natural,
secondary, sorted or aggregate cursor and flushing the cache now yields
`CursorKilled` 237. Refresh without ending persists the active session while its
cursor continues, and unrelated writes can commit. Sessionless cursors remain
active until explicitly killed. Ending an ordinary find/count/distinct/aggregate
operation permits the cache flush but leaves that command running; a subsequent
killSessions produces `Interrupted` 11601. Full error replies and raw BSON
captures are retained. These cases are registered in the isolated session suite.

Validation used the frozen `mako-mongodb-snapshot-concurrency-v1` binary, SHA-256
`c52c5c0ea88a28d392500865dae86f9d8261fa185b6d23c2911ec2e81ec0fcb1`.
Passed 8,494 unique Python comparisons: 1,334 registered session cases, 3,479
session metadata/phase/cursor/option cases, 60 raw BSON identifier cases, 1,703
listing/statistics cases and 1,918 dataSize cases. The separate ten-case focused
run is included in the registered count, not added twice. Passed 232 MongoDB
Rust tests and 25 native-engine tests, plus all 60 Node scenarios across 57
driver files. Formatting and Clippy passed. Build snapshots preserve 420 input
paths; all Rust, fixture and package inputs remain unchanged. Only the README
was revised afterward. The final source archive records that documentation
change separately. Evidence is indexed in
`tests/mongodb/snapshot_concurrency_observations_provenance.json`.

The older frozen full run at `492390926815d4fced9ef959ebbc0ea2cce9e7eb` terminated
with exit 1. Its server panicked while sizing a duplicate-key error containing
non-UTF-8 BSON string bytes. Full-run verification confirmed that no successful
integration report exists. The offending string accessor was already replaced
with byte-aware sizing by `d231bde017`; all 60 raw BSON identifier scenarios pass
on this checkpoint's executable. The old failure, source manifest, logs and
failed verification remain preserved. This checkpoint is not a full-suite pass.

A new adverse probe confirms a remaining write-side concurrency gap. During a
long update scan, session refresh returns in roughly 1 ms on the reference while
the update remains active. Mako's write transaction keeps the global gate for
about 8.8 seconds, so refresh completes only after the update finishes. The
probe's exit 0 means the mismatch was successfully captured, not that conformance
passed. Its command replies, completion ordering and timings are preserved in
`probe-session-end-write-v1.json` outside passing coverage.

Next, move expensive write-side candidate selection/evaluation out of the global
write gate while retaining atomic per-document mutation, certified rechecks,
index uniqueness and cursor continuation semantics. Do not enable writes in the
snapshot-read mode or retry stateful cursor closures blindly. Verify update,
delete, findAndModify and bulkWrite under concurrent session refresh and document
changes. Also audit long-read DDL invalidation/yield behavior and initial session
refresh scheduling. Handshake session negotiation remains disabled. Authentication,
causal consistency, retries, transactions, distributed execution and complete
validation/resource/failure audits remain incomplete. Registered Python coverage
increases by ten to 1,196,271 checks including 24 safety checks; command inventory
remains 30 partial and 130 pending, with both completion and inventory-audit flags
false.

### Checkpoint: write selection permits concurrent session persistence

The write-side session-refresh mismatch captured after `695e24c2a` is fixed for
update, delete, findAndModify and bulkWrite selection and update-expression
execution. These operations prepare their changes using immutable native read
snapshots outside the storage gate. Their write transactions retain the gate
across mutation, index maintenance and native prepare/certify/apply. Snapshot
transactions still reject writes, and the default native certification contract
is unchanged.

A prepared write records the collection generation, physical record and insertion
incarnation, exact stored BSON and snapshot position. Commit checks the generation,
incarnation and bytes before applying a selected document's change. An unrelated
write does not invalidate that selected document. Empty upsert selection requires
an unchanged native applied position, so an intervening insert cannot be missed.
This check conservatively retries after unrelated commits too. Selected secondary
indexes must still exist before mutation.

Single-document writes rerun immutable selection after a failed value check.
Multi-updates retain the selected record and refetch it, re-evaluate the original
predicate and recompute the update without advancing their scan again. Deleted,
recreated or nonmatching records are skipped. Existing deduplication for records
whose indexed values move remains in place. An empty multi-upsert rescans after
an intervening commit. Stateful cursor, deduplication and spill progress are not
replayed as transaction closures.

Delete selection retains staged batches and their existing document/byte limits,
reverse drain order and query rechecks. Commit validates every candidate before
removing any document. If a value changed, it refetches that batch's retained
record identities and re-evaluates their original predicates outside the gate.
A predicate error commits none of the batch. Previously committed batches stay
committed. Collection replacement and selected-index invalidation still fail
rather than applying changes to a replacement namespace.

Five new adapter Rust tests cover value/incarnation guards, unrelated writes and
empty-selection invalidation, concurrent multi-update counts, concurrent upsert
insertion, complete delete-batch validation and recheck-error rollback. Existing
concurrent findAndModify image, write-scan deduplication and delete-resource tests
now exercise the new orchestration. All 237 adapter Rust tests and 25 native
engine tests passed. Formatting and adapter Clippy passed. All 60 Node scenarios
across 57 driver files passed.

Sixteen new live scenarios compare against MongoDB 8.0.38. They exercise expensive
predicates in single/multi updates and deletes, corresponding bulk writes,
findAndModify update/remove, and expensive update pipelines including upserts.
Each command remains active while endSessions, cache persistence and an unrelated
write complete. A subsequent killSessions must return the reference's complete
Interrupted 11601 reply, including executor context. Stored BSON must remain
unchanged after cancellation. The reference's currentOp confirms execution;
Mako's pending response and required interruption establish its active state.
The scenarios are registered in the isolated session suite, which passed all
1,350 checks. The focused sixteen-case rerun is already included in that count.

The frozen executable is `mako-mongodb-write-concurrency-v2`, SHA-256
`5752aa34b8c671c40f167b4caa0bb7edf65453ba3be7942f7fa99097b3f0be49`.
The update/findAndModify regression matrix passed 18,744 checks; delete batching
and failure regressions passed 208 checks. The corrected bulk matrix passed
3,596 checks, including oversized replies and result limits. Together with the
registered session suite, this is 23,898 unique Python checks. Build archives
preserve 420 paths;
compiled sources, fixtures and package inputs remain unchanged. Only the README
was revised after the build.

The first broad runner repeated child fixture helpers after their parent checks,
ran the cold-clock case after timestamp use, and assumed every capture callback
accepted two arguments. Those mistakes caused fixture duplicates, an invalid
cold-clock precondition and callback errors. The corrected runner calls the
parent suites once, runs the cold-clock case first and accepts the actual callback
arguments. Test assertions and expected results are unchanged. Failed runs and
captures remain preserved and do not contribute to final totals. An initial
sixteen-case reference-only probe likewise contributes no candidate coverage.

A supplemental upsert probe checked initially absent namespaces with another
insert committing during update evaluation. Single and multi upserts completed
on both engines with the same replies and final documents. Command setup creates
the collection before selection, so the suspected absent-collection generation
race did not occur. These two observations are retained separately from registered
case counts.

A startup probe found the next session mismatch. With defaults, MongoDB had
`config.system.sessions` at the first post-ready sample. Mako did not create it
through two seconds because its first refresh waits for the five-minute interval.
With periodic refresh disabled, both kept the collection absent. The successful
probe exit records an observed mismatch, not passing conformance. Its samples,
raw replies and logs are preserved. Fix initial scheduling and verify default,
disabled and periodic refresh before enabling driver session negotiation.

The pinned [periodic runner source](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/util/periodic_runner_impl.cpp)
runs the first job immediately and calculates the next deadline from that run's
start. Mako currently waits both before its first run and for a full interval
after each completion. The source is preserved with its URL and hash in
`session_startup_reference_sources_v1.json`; the scheduling fix should cover both
differences.

`logicalSessionTimeoutMinutes` remains absent from the handshake. Full yield/DDL
invalidation, cancellation, storage-failure, plan-cache, validation and resource
audits remain open. Index maintenance still holds the write gate. Authentication,
retryable writes, causal consistency, transactions and distributed execution
remain incomplete. Registered Python expectations increase by sixteen to
1,196,287 checks including 24 safety checks. Inventory remains 30 partial and
130 pending commands, with completion and inventory-audit flags false. No new
full-suite run was launched; the previously recorded full-run failure remains
preserved. Evidence for this checkpoint is indexed in
`tests/mongodb/write_concurrency_observations_provenance.json`.

Twenty closed earlier executables were moved byte-for-byte to
`/home/users/shuai/mako-archive/mongodb8-evidence-20261203` when the local artifact
disk ran low. Their original paths remain symlinks, and the container wrapper
mounts the archive read-only. Hashes were verified before copying, after copying
and after replacement. Current test binaries and captures were not moved. The
relocation manifest and script are retained with the checkpoint evidence.

### Checkpoint: session scheduling and driver negotiation

The storage-backed endpoint now advertises `logicalSessionTimeoutMinutes` in
successful hello, isMaster and ismaster replies. It uses the configured timeout,
including zero and nondefault values, and advertises it when periodic refresh is
disabled. The storage-free protocol endpoint still omits the field because it
has no session cache. Failed handshakes and ping replies do not acquire session
capability fields. The server remains a standalone and does not advertise
replica-set or transactional deployment capabilities.

Session refresh now starts immediately. Each next deadline is based on the start
of the preceding run, matching the pinned MongoDB periodic runner. An overlong
run can start its successor immediately; waiting remains bounded so shutdown is
observed. Three new native tests cover initial persistence before the five-minute
default interval, a refresh held past its interval while inspecting cursors, and
configured handshake values with refresh disabled and session capacity zero.
The delayed-cycle test persists a second session within half a second after
releasing a run held for more than its one-second interval. It would fail if the
worker added another full interval after completion.

Six isolated startup profiles exercise default settings, two- and zero-minute
timeouts, disabled refresh, a 200 ms interval and a small session cache. Their
42 comparisons check the three handshake aliases, error/ping behavior, initial
collection presence and the exact TTL-index BSON. Startup tests use bounded
polling rather than assuming initialization finishes before the listener becomes
ready. The reference thread signals that it has started before running its job.

Nine real PyMongo scenarios verify implicit cursor sessions, explicit catalog,
write and aggregate requests, interleaved session-bound cursors, persisted driver
identities, standalone transaction rejection before mutation, local rejection of
ended sessions and endSessions cleanup when the client closes. Retryable writes
are enabled in the client options; ordinary writes correctly omit transaction
numbers on the standalone. A new Node driver scenario exercises the corresponding
implicit/explicit cursor, catalog, write, transaction-rejection and pool-cleanup
behavior. Existing Node scenarios now also run with implicit sessions negotiated.

The first Node run failed a new test assertion that expected code 20 directly on
the thrown error. With retryable writes enabled, Node wraps this error and retains
the server response on originalError. The unchanged original test also failed on
MongoDB alone with that same wrapper. The corrected test asserts the exact wrapper
message and original error code, name and message, then compares both engines.
No production change or relaxed server-error expectation was needed. The failed
run, frozen original test, reference-only reproduction and corrected run are
preserved.

Validation passed on the frozen `mako-mongodb-session-negotiation-v1` executable,
SHA-256 `dd6c57fd8d6069e63fa9c155e7da04499f0304674e6ac1e868382ca8c906efb7`.
Passed 4,954 Python checks: 1,401 registered session cases plus 3,553 protocol,
session metadata/phase/cursor/option and raw BSON identifier regressions. Passed
240 adapter Rust tests and 25 native-engine tests, all 61 Node scenarios across
58 driver files, formatting and Clippy. Build archives contain 421 inputs; all
compiled sources and fixtures are unchanged after the build. Only README text
was revised afterward. Python helper code used by the session runner is unchanged;
the integration launcher gained the new hello assertion, Node registration and
report field after that run began. Its old input is bound to the parent commit,
and the later regression run records the final launcher. The frozen Node test
copy retains the original failed assertion separately from its correction.

A follow-up probe captured 128 differences for direct commitTransaction and
abortTransaction requests. MongoDB recognizes these commands on a standalone,
returns typed parsing and help responses, enforces the admin database, and gives
transaction-state or deployment errors. Mako currently returns CommandNotFound
before those checks. For example, a bare admin commit returns CommandFailed 125
on the reference; a valid session and transaction number returns IllegalOperation
20. The probe includes two databases, session/transaction metadata, strict API,
unknown fields and help. Its successful exit records the mismatch, not passing
conformance. Implement these command contracts next, retaining the broader
replicated transaction work as incomplete.

Evidence is indexed in
`tests/mongodb/session_negotiation_observations_provenance.json`. Registered
expectations are 1,196,339 Python checks including 24 safety checks and 61 Node
scenarios. These are coverage expectations, not a full-suite pass. Command
inventory remains 30 partial and 130 pending; completion and inventory-audit
flags remain false. Authentication, causal consistency, retryable writes,
replicated transactions, distributed execution and full validation, parameter,
cancellation, storage-failure and concurrency/resource audits remain open.

### Checkpoint: standalone transaction-ending commands

The engine-backed endpoint now recognizes `commitTransaction` and
`abortTransaction`. A bare admin request returns `CommandFailed` 125 instead of
`CommandNotFound`. Valid transaction metadata still returns the standalone
`IllegalOperation` 20 before execution. The endpoint remains a standalone;
replicated transactions, commit/abort execution and recovery are not implemented.

The parsers handle the unused command parameter, optional commit timestamp,
recovery-token document, Stable API v1, help, database restrictions, session
metadata, deadlines and concerns. Generic request types precede command-specific
IDL fields. Session initialization follows typed validation and precedes help,
admin-database checks and runtime concern extraction. The distinction matters for
both error precedence and persisted session activity. Invalid database names have
separate construction and runtime checks. Abort accepts majority read concern,
rejects available and linearizable concerns with its transaction-specific
diagnostic, and requires replication for snapshot concern. Commit retains its
local-only read-concern contract.

The pinned reference definitions are
[transaction command implementation](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/db/commands/txn_cmds.cpp),
[transaction command IDL](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/db/commands/txn_cmds.idl)
and [generic arguments](https://raw.githubusercontent.com/mongodb/mongo/r8.0.38/src/mongo/idl/generic_argument.idl).
Downloaded copies and hashes are preserved. The original 128-case mismatch
capture from the session-negotiation checkpoint remains intact.

Added 2,700 typed and error-order comparisons plus 328 raw BSON and metadata
interaction cases. The native fixture test compares full encoded replies,
including field order, numeric types and invalid UTF-8 error bytes. Wire tests
repeat the same requests against the candidate and reference. Twenty-eight
session-cache cases verify which errors and help requests attach a session.
Eleven PyMongo scenarios inspect direct commands, actual transaction-ending
requests and failure events, and confirm rejected transactions leave data intact.
The Node scenario checks its automatic transaction metadata and corresponding
server and driver errors.

The raw fixture expansion initially found eight differences. API-version
validation now accepts raw string bytes as strings, and read-concern enumeration
errors retain those bytes. Write-concern modes containing NUL now return
Location103742. Seventy-one cross-command tests found a further 22 ordering
differences in the first binary: unknown fields and the journal/fsync conflict
must win over NUL validation. The final parser preserves that order. The tests
cover eleven write commands and four read/session commands, checking full reply
bytes and unchanged documents, collections and indexes.

Two new Node assertions needed correction. Direct commit/abort calls acquire
txnNumber and autocommit from the Node driver even without startTransaction, so
their standalone result is code20. Transactional inserts wrap that error even
when retryWrites is false. Each unchanged failed test was rerun against MongoDB
alone and failed identically. The final test asserts the attached transaction
metadata, exact wrapper message and original server error fields. The failed
tests, copied executables, reference reproductions and logs are retained.

Validation passed on `mako-mongodb-transaction-contract-v2`, SHA-256
`79892b17c6a533925271b61a3f5f31501aa09c197aea26544cd49026611a66ca`.
Passed 9,848 Python checks: 4,539 in the registered session suite and 5,309
protocol, session and shared-concern regressions. The registered suite adds
3,138 checks. Passed all 241 adapter Rust tests and all 62 Node scenarios across
59 driver files, formatting and the repository Clippy command. An initial
Clippy invocation omitted --no-deps and failed on pre-existing dependency dead
code; the repository command passed, including after the final production edit.
All 424 build inputs are archived. Compiled sources and fixtures remain unchanged
after the final build; only README text changed. Final Python and Node test
inputs are bound to their manifests and copied driver files.

A follow-up 102-case probe captured 204 observations and 102 differences for
stmtId, clientOperationKey, $clusterTime, missing/nonstring/raw-byte database
names and duplicate command fields. These are known mismatches, excluded from
passing coverage. The reference accepts or validates those generic fields;
the candidate still reports unknown fields. Duplicate requests receive reference
IDL errors but currently close the candidate connection. Expand generic parsing
and preserve duplicate-field diagnostics next, using the captured cases before
claiming broader command conformance.

Evidence is indexed in
`tests/mongodb/transaction_command_observations_provenance.json`. Inventory is
32 partial commands and 128 pending, with completion and audit flags false.
Registered expectations are 1,199,477 Python checks including 24 safety checks
and 62 Node scenarios. These expectations are not a full-suite pass. The frozen
full integration run at parent `2fff04132` remains separate and uses its own
source, executable and tools; its process must be consumed to a terminal result.
Authentication, causal consistency, retryable writes, replicated transactions,
distributed execution and complete wire, namespace, cancellation, storage-failure
and resource/concurrency audits remain open.

### Checkpoint: ordered transaction metadata and wire replies

Transaction-ending commands now accept the ignored `stmtId` and validate
`clientOperationKey` and `$clusterTime`. Database names retain their BSON string
bytes in namespace and admin-database diagnostics. The request parser preserves
field order and nested duplicate fields until each typed parser reaches them.
Optional nulls do not always count as fields: the captured rules distinguish
nullable IDL fields, custom parsers and opaque values. Declared BSON types are
checked before duplicate detection; nested parsing and value constraints follow
it. This closes the previous checkpoint's 102 recorded generic, database and
duplicate-field differences.

The wire decoder retains the original transaction command body after structural,
size and depth validation. These commands ignore document-sequence sections,
matching the reference. Duplicate command fields now return BSON errors and leave
the connection usable. Checksummed OP_MSG requests receive checksummed replies;
`moreToCome` still suppresses replies, including error replies. Other commands'
duplicate-field behavior remains an open audit.

Added 2,000 generic/database/duplicate cases, 522 validation-order edge cases and
72 persistent-socket cases. Native fixtures include the original 102 differences
and compare full reply bytes. The edge cases exposed 62 additional differences,
including numeric conversion and error text in read metadata. The first socket
capture failed because its reader assumed replies never contain a checksum.
The corrected reader validates response CRC-32C and records reply flags; its
reference capture and candidate comparison pass. Failed inputs and logs remain
preserved alongside the final captures.

Validation passed on `mako-mongodb-transaction-generic-v1`, SHA-256
`2fc212bd51fd1fc86348f5ced5aa3f13e2b4c1ca0a0ca53047e78bded7124b92`.
Passed 12,442 Python checks: 7,133 registered session-suite checks and 5,309
protocol/session/shared-concern regressions. Passed all 243 adapter Rust tests,
62 Node scenarios across 59 driver files, formatting and repository Clippy.
The registered suite adds 2,594 checks. All 428 build inputs are archived.

The frozen full run at `2fff04132` ended with exit 1 while waiting for a raw
statement-hint reply. It did not produce a passing integration report. Repeating
the unchanged 432-case statement-hint suite against that run's frozen binary and
reference passed; all 1,726 frozen inputs were verified first. This does not
resolve the timeout. The next full run will capture each top-level test boundary,
the statement request and endpoint, process/thread state and temporary-storage
usage. Keep that diagnostic run separate from checkpoint validation.

Evidence is indexed in
`tests/mongodb/transaction_generic_observations_provenance.json`. Inventory remains
32 partial commands and 128 pending, with completion and audit flags false.
Registered expectations are 1,202,071 Python checks including 24 safety checks
and 62 Node scenarios. They are not a full-suite pass. Internal generic arguments,
authentication, causal consistency, retryable writes, replicated transactions,
distributed execution and complete validation, cancellation, storage-failure and
resource/concurrency audits remain open.


### Checkpoint: build and connection diagnostics

Added `buildInfo`, its `buildinfo` alias, and `connectionStatus`. The build reply
reports Mako's compiler, target, source revision and storage engine. Its version
is `8.0.0-mako-0.1.0`, with the MongoDB compatibility target separately labeled
in `buildEnvironment`; it does not copy MongoDB's source hash, JavaScript engine,
TLS library or allocator. Source exports can set `MAKO_MONGODB_SOURCE_REVISION`.
The current unauthenticated endpoint reports empty authenticated-user and role
arrays, plus an empty privilege array when requested. Authentication and role
management remain pending.

These commands preserve raw field order, duplicate fields and database string
bytes through validation. They share the transaction parser's generic metadata,
API, session and database checks. Reference comparisons cover command parameters,
`showPrivileges` conversion, help, concerns, deadlines, session effects and error
precedence. Build commands reject document sequences; connection-status commands
ignore them as the reference does. Persistent-socket checks exercise checksums,
reply suppression and connection reuse after errors.

The 1,611 raw-command comparisons validate build reply shape and implementation
values explicitly before normalizing build-specific fields. Other replies retain
full byte comparisons, including invalid UTF-8 error text. Added 288 wire cases,
42 session-activity cases, 20 PyMongo checks, one Node scenario and native fixtures.
The first native run exposed 17 help-text mismatches, which were corrected. The
first Python run exposed an overly strict UTF-8 decode in its reply normalizer;
the corrected reader leaves error replies untouched. All failed inputs and
observations remain preserved.

The first registered session run failed on the reference: its anonymous 30-row
scan completed naturally before the control commands could interrupt it. An
unchanged isolated reproduction passed. The test now uses 3,000 rows, preserving
all overlap and interruption assertions and the harness socket timeout. An
intermediate attempt also added `maxTimeMS`; a captured Mako reply rejected that
unsupported ordinary-read option. That attempt is preserved, and read deadlines
remain an explicit gap. The final concurrency test adds no command option.

Validation passed on `mako-mongodb-connection-diagnostics-v1`, SHA-256
`8eca2d8cf8d9b4c97d951a67374704d1c699811d5957f0268bfb69b7f7d31770`:
9,094 registered session checks and 5,309 protocol/session/concern regressions,
244 adapter Rust tests, and 63 Node scenarios across 60 driver files. Formatting,
Clippy and the build passed. The separate 1,961-check diagnostic run passed and
is included in the registered count, not added twice. All 430 native build inputs
are archived; only README documentation changed afterward. Test manifests retain
the failed versions as well as the final executed sources.

Evidence is indexed in
`tests/mongodb/connection_diagnostic_observations_provenance.json`. Inventory is
34 partial commands and 126 pending, with completion and audit flags false.
Registered expectations are 1,204,032 Python checks including 24 safety checks
and 63 Node scenarios. These expectations are not a full-suite pass. The separate
full run remains active against frozen commit `a2cca1e28`, its prior executable
and 1,745 immutable inputs; this diagnostic implementation is outside that run.
Ordinary-read deadlines, authentication, retryable writes, replicated transactions,
distributed execution and the remaining command/operator and operational audits
are still open.

### Checkpoint: upserts progress during unrelated writes and cleanup

The frozen full run on `a2cca1e28` terminated with status 1. All 1,745 frozen
inputs still matched their hashes. Its 311th statement-hint case timed out after
120 seconds: an unordered multi-upsert with a forward natural hint. Thread
samples showed the cleanup worker continuing to commit while the upsert retried.
The empty-selection guard compared the global native commit position, so any
unrelated write could force another scan.

A reproduction using the captured command kept writing another collection. The
reference finished while those writes continued. The old Mako executable stayed
pending for the eight-second observation window and completed only after the
writer stopped. The new registered regression covers that command, a single
update upsert, findAndModify and bulkWrite. The reference passes all four; the
old executable fails the first bounded-progress assertion. Commands, replies,
stored BSON, timings, thread stacks and failed attempts are retained.

Empty-selection guards now compare a durable collection revision. Each document
mutation writes its native snapshot position under key kind 11 and the collection
data identifier, in the same transaction as the document and index changes.
Inserts, ordinary and bulk updates/deletes, TTL removal and stored-session
refreshes participate. Selected-record guards and index identity checks retain
their existing behavior. Legacy stores without revisions remain readable; the
first mutation creates the stamp. Dropped-collection cleanup reclaims it.

Native checks cover unrelated cleanup, rollback, insert/delete ABA, same-size
updates, legacy records, restart and session refresh. Review found the direct
session-refresh mutation after the initial candidate passed; the final candidate
includes that path and repeats validation. It passes 4,276 write comparisons,
9,094 registered session checks, all 247 adapter Rust tests and 63 Node scenarios
across 60 driver files. Formatting, Clippy and the build pass. The four new cases
are included in the write count. Final candidate `mako-mongodb-upsert-progress-v4`
has SHA-256 `e26266eac984f8ca067deb7a845d7f3159e9dbb5923bf54465b32d53d93ec7d0`.

Evidence is indexed in
`tests/mongodb/upsert_progress_observations_provenance.json`. Registered full-suite
expectations become 1,204,036 Python checks including 24 safety checks and 63 Node
scenarios. They are not a new full-suite pass. The next full run freezes this
commit, executable and test inputs. Operation-inspection work remains preserved
separately and will resume after the fix is integrated. Same-collection upsert
retries remain conservative. The command inventory stays at 34 partial and 126
pending; completion and inventory-audit flags remain false.

### Checkpoint: live operation inspection and cancellation

Added listener-local `currentOp`, `killOp` and the collectionless `$currentOp`
source. Connections own operation scopes, unique active IDs and cancellation
state. Ending a request removes its operation without affecting another request
on the connection. Session interruption and operation interruption share the same
execution token. Write diagnostics report the executing update/delete/bulkWrite
statement, and cursor diagnostics retain the originating command.

The source defers its snapshot when the first batch is empty. It uses the common
aggregation executor for filters, projections, sorting, grouping, limits and
expansion, and reports idle cursors when requested. Cursor metadata includes
creation/access dates and document/batch counters. Collectionless getMore calls
carry the remaining processing-time budget; time spent idle does not consume it.
Expired or killed pinned cursors are removed. Diagnostic truncation preserves the
comment and applies independently to the current and originating commands.

Validation preserves duplicate source-option fields and returns the reference's
ordered validation errors instead of closing the socket. Other aggregate fields
retain their existing duplicate-field limitations. The endpoint reports Mako's
own query framework and scan descriptions. MongoDB lock, WiredTiger and query
engine internals are not fabricated.

The registered operation checks cover 987 exact validation replies, 18 live
cancellations, 24 pipeline/batch combinations, five cursor lifecycle checks,
four processing-deadline cases and 72 truncation cases. They pass against
MongoDB 8.0.38 with the real wire protocol. The Node driver scenario exercises
collectionless aggregation, session IDs, idle cursors and killing a running
query. Native checks cover operation ownership, nested write phases, deadline
isolation and collectionless pipeline execution.

The first runtime probes exposed lost deadlines on deferred cursors and socket
closure for duplicate options; both were fixed. The native fixture collector
initially included two getMore replies requiring live cursors. Those observations
remain preserved, while deadline behavior is checked by runtime tests. The parser
fixture now contains 594 independent requests. The initial byte-level truncation
probe counted reply-envelope field ordering as differences; registered checks
compare the complete reported command BSON and validate the envelope separately.

Final validation passes 254 adapter Rust tests, formatting, Clippy and the build;
10,204 registered session/diagnostic checks; 3,448 aggregation checks; 7,214 group
and sort checks; and 64 Node scenarios across 61 driver files. The 1,110 new
operation checks are included in the session total. The regression runner
accidentally called the already-covered aggregation lifecycle check twice and
failed on its existing reference data; the successful 3,448 checks remain
preserved and the remaining group/sort checks ran separately. Evidence is indexed
in `tests/mongodb/operation_observations_provenance.json`.

Registered full-suite expectations become 1,205,146 Python checks including
24 safety checks, and 64 Node scenarios. These totals are expectations, not
a successful full-suite run.

This checkpoint is partial. Authentication and authorization, background and
idle-transaction reporting, distributed operation IDs and cancellation, complete
execution diagnostics, remaining wire/option combinations and the full resource
and concurrency audit remain open. Ordinary collection-read deadlines remain
outside this checkpoint. The overall compatibility and inventory-audit flags
remain false.

### Full regression follow-up: descending-index partial write failure

The full run on `dda2ef38a` ended with status 1 after 67 completed checks. All
1,755 frozen inputs still match their hashes. It passed the statement-hint cases
that previously stalled, then failed `statement_scans` case
`['descending', 1, 1, 5]`. Both engines returned the same divide-by-zero error,
but their records changed before the error differed. The source, executable,
logs and failure are retained in `full-upsert-progress-failure-v1.json`.

The captured command passed twelve isolated repetitions with a preceding hinted
read, one hundred without that read, and a fresh full 672-case statement-scan
matrix. These passes do not resolve the full-run failure. Its history or timing
dependency still needs a reproduction, and a new complete-suite pass is required.

### Checkpoint: durable record sequencing

Driving the real BSON ObjectId generator across its 24-bit counter boundary
reproduced the full run's partial-write difference. All twelve generation tokens
had the same timestamp and process bytes. The counter wrapped between records
11 and 3, putting record 3 ahead of record 7 in the descending-index scan.
Record 3 changed before record 7 raised divide-by-zero. The original full run
did not retain its generation tokens, so this reproduction identifies a matching
failure mechanism without claiming those original tokens were observed.

Internal record identities now come from a durable increasing 96-bit sequence.
Allocation commits or rolls back with each inserted record. The singleton
survives document deletion, collection cleanup and restart. Upgrade initializes
it by streaming existing generations and forward locators before index backfill.
Existing identities remain unchanged, including legacy rows without generation
tokens. New locators for those rows use the sequence. Client-visible ObjectIds
still use the BSON generator. Exhaustion returns an error without wrapping.
Older executables must not write an upgraded database; the new implementation
does not rescan identities once the sequence exists. Existing legacy tie order
is preserved rather than rewritten.

Validation passes 262 adapter Rust tests, formatting, Clippy and the build.
Eight new native tests cover byte carries, rollback, unique-index rejection,
concurrent writers, delete/reinsert, cleanup, reopen, upgrade, corruption,
exhaustion and the ObjectId counter boundary. The boundary reproduction runs in
its own test executable to isolate the process-global ObjectId generator.
Its final starting counter leaves eight slots instead of sixteen because record
allocation no longer consumes an ObjectId. The original failing source and
generation captures remain archived.

All 2,189 targeted Python comparisons pass against MongoDB 8.0.38. They include
96 restart cases using a fresh database, 96 upgrading a database written by
the previous executable, 672 indexed statement scans, 432 write-hint cases,
548 statement-option cases, 341 bulk-write cases and four upsert-progress cases.
Restart cases compare exact replies and stored BSON for index creation before
and after appending data, single writes, moving index keys, partial errors,
findAndModify and bulk writes. All 64 Node scenarios across 61 driver files pass.
Evidence is indexed in `tests/mongodb/record_sequence_observations_provenance.json`.

The 96 fresh restart cases are registered in the full suite. Expected totals
become 1,205,242 Python checks including 24 safety checks and 64 Node scenarios.
These are expectations, not a complete-suite pass. The frozen operation run on
`e561d895d` remains separate from this fix. A new frozen run must validate this
checkpoint. Command statuses remain 36 partial and 124 pending, with completion
and inventory-audit flags false.


### Full regression follow-up: database-listing deadline assertion

The frozen operation run on `e561d895d` ended with status 1 after 86 completed
checks. Its 1,769 frozen inputs remain unchanged. The stopped reference and Mako
databases are preserved with 344 file hashes. `database_listing_envelope` case
47 supplied Decimal128 `1.5` as `maxTimeMS`, which becomes one millisecond.
Mako expired while MongoDB returned database names. An exact-success assertion
with that budget depends on engine speed and accumulated catalog size. The
parser case now uses Decimal128 `60001.5`; expiration has separate stress tests.
The original frozen run and its failure remain unchanged.

A host-only verification first failed because the frozen virtual environment's
absolute interpreter symlink resolved to a different Python executable. Repeating
verification inside the matching container verified all inputs. This was a
verification-environment difference, not source mutation. The next frozen runner
copies the interpreter executable and pins the container image ID. See
`full-operation-failure-v2.json` for the terminal failure and database manifests.

A separate expensive database-list filter exposed a product bug. With a 100 ms
budget, the reference expired in 0.183 seconds. The previous Mako executable
needed killOp after three seconds and returned Interrupted after 4.608 seconds.
The bounded runner treats rescue as failure and preserves both captures. The
filter now shares the operation deadline, and the final candidate expires with
code 50 without rescue.

### Checkpoint: ordinary read deadlines

Find, ordinary aggregation and count now accept positive `maxTimeMS`. Distinct
and database-list filter expressions share the operation deadline, allowing
individual expensive expressions to interrupt. Typed read requests preserve the
reference IDL type and negative-value errors before the generic numeric parser.
Legacy count and distinct follow safeNumberLong conversion. Decimal fractions
truncate and Decimal NaN becomes zero; the nonintegral rejection applies to
Double values. The reference capture contains 750 cases, and 222 exact command
and reply BSON pairs run in Rust tests.

A cursor stores its remaining processing time after each returned batch and
restores that budget for its next request. Time spent idle does not count.
Expiration while executing getMore destroys only that cursor. The same mechanism
now covers ordinary and $currentOp cursors. getMore's own `maxTimeMS` is an
awaitData wait limit. Any supplied value on a valid ordinary cursor, including
zero, is rejected before pinning or advancing it. Invalid values and unknown
cursors retain the captured parser and lookup errors.

Validation passes 265 adapter Rust tests, formatting, strict Clippy and the
build. The final candidate passes 20,184 targeted Python comparisons
and all 10,204 registered session checks. Their 987 operation-validation cases
and four operation-deadline cases overlap, giving 29,397 distinct comparisons.
All 65 Node scenarios across 62 files pass. The 870 new registered cases comprise
750 typed argument cases, 12 execution cases, eight batch/idle cases, 98 rejected
continuations and two database-listing cases. Earlier runtime-only and Node runs
also pass, but the reported checkpoint totals use the final executable.

Failed intermediate attempts remain archived. Native V1 missed a bulk-write
cursor initializer; V2 used the wrong database in a $currentOp test. V3 passed
native tests but the parser differential run found nine distinct Decimal
mismatches. V4 fixed those conversions. V5 also connects the database-list filter
to the operation deadline. None of those earlier failures is counted as a pass.
Evidence is indexed in `tests/mongodb/read_deadline_observations_provenance.json`.

Registered full-suite expectations become 1,206,112 Python checks including
24 safety checks and 65 Node scenarios. These are expected totals, not a full
pass. The frozen record-sequence run on `578dbc84c` remains separate and uses
the older one-millisecond listing assertion. This checkpoint needs its own
frozen full run. Command statuses stay 36 partial and 124 pending; completion
and inventory-audit flags stay false. Default read deadlines, tailable/awaitData
behavior and complete validation-order/cancellation/resource audits remain open,
along with authentication, retryable writes, replicated transactions, distributed
execution and the other command and operator gaps.


### Full regression follow-up: record-sequence run

The frozen record-sequence run on `578dbc84c` ended with status 1 after 87
completed checks. Its 1,774 frozen inputs were verified unchanged in the matching
container, and 136 stopped database files are preserved and hashed. It reached
the same database-listing case 47 that required success within a one-millisecond
budget. The read-deadline commit already corrects that assertion and tests
expiration separately. The original failure remains preserved in
`full-record-sequence-failure-v1.json`. The separate frozen read-deadline run is
tracked by its own launch receipt and must be checked for its terminal result.

### Checkpoint: ordinary read concerns

Find, aggregate, count, distinct and getMore now share ordered read-concern
validation. Generic argument type/duplicate checks precede command-specific
validation. Typed commands skip optional nullish concerns; the legacy distinct
parser retains its first original concern element. Nested parsing preserves
field order, duplicate errors and raw string diagnostics. OpTime's term is
optional and defaults to -1; exact integer conversion follows the reference's
Double/Decimal differences. MongoDB r8.0.38 source and captured replies are
retained with digests.

Local, available and majority reads follow standalone behavior. No replicated
majority guarantee is advertised. Snapshot and linearizable reads fail with the
reference standalone errors. Count rejects snapshot before replica-set checks.
getMore rejects afterClusterTime even though originating reads report the
standalone replication error. Invalid continuation concerns leave a live cursor
usable. Find, aggregate and getMore also return their reference help text, and
tested parser/type and validation-order cases now match.

The $currentOp source retains its local-only concern restriction. Its parser
previously read a decoded document and lost duplicate fields; a 73-case probe
found 31 mismatches. The first fix preserved ordered validation. An additional
20-case probe checks duplicate non-local levels and null values, including the
error suffix generated from the effective parsed level. Those captures are part
of the native and wire regressions.

Validation passes 267 adapter Rust tests, formatting, strict Clippy and the
build. Two native tests compare 1,711 typed and 438 raw reference BSON pairs.
The final candidate passes 28,484 targeted Python comparisons and
all 10,204 session checks. The 991 overlapping operation cases are counted once,
for 37,697 distinct comparisons. All 66 Node scenarios across 63 driver files
pass, including inherited concerns, explicit sessions and cursor continuation.
New registered coverage comprises 3,930 collection-state validation cases,
424 parser-order cases, 365 raw BSON cases, 80 wire exchanges, 93 $currentOp
concern cases and 144 cursor histories: 5,036 total.

The initial baseline, failed intermediate builds and differential failures remain
archived. Native V1 exposed missing find fields, V2 exposed optional OpTime terms
and numeric conversion diagnostics, and V3 isolated Double NaN diagnostics.
V4 passed the initial fixtures; the later $currentOp probes required further
ordered parsing and effective-level diagnostic fixes. Evidence is indexed in
`tests/mongodb/read_concern_observations_provenance.json`.

Registered full-suite expectations become 1,211,148 Python checks including
24 safety checks and 66 Node scenarios. These are expected totals, not a full
pass. This checkpoint requires its own frozen full run. Command statuses remain
36 partial and 124 pending, with completion and inventory-audit flags false.
Replicated concerns, snapshot/causal/linearizable execution, default concern
configuration, remaining generic arguments, full validation/resource audits,
authentication, retryable writes and distributed execution remain open.


### Full regression follow-up: metadata timing assertions

The frozen read-deadline run on `3c3e95f13` passed the corrected database-listing
assertion and ended at `database_stats` after 93 completed checks. All 1,782
frozen inputs remain unchanged. The stopped reference and Mako databases are
preserved with 1,867 file hashes in `full-read-deadline-failure-v1.json`.
Four database states differed on Decimal128 `1.5` as `maxTimeMS`. That value
becomes a one-millisecond deadline: Mako returned code 50, while MongoDB returned
statistics. These parser cases required completion within that budget.

A replay used independent copies of those stopped databases and the committed
read-concern executable. It retained 198 replies across dbStats, collStats and
dataSize, eleven database/collection states, three budgets and three repetitions
on each engine. One-millisecond Mako requests alternated between success and
expiration. collStats also returned its permitted namespace-only result while
waiting for a lock. Every no-deadline and Decimal128 `60001.5` reply matched the
same engine's normalized baseline; stored documents and indexes remained intact.
The original stopped databases were verified unchanged before and after replay.

The three argument matrices now use Decimal128 `60001.5`. They retain the
Double `1.5` rejection and all other type/error checks. The full statistics
suite then exposed a separate lock-timing assumption in its `waitForLock: false`
case. MongoDB r8.0.38's storage_stats.cpp returns success without storage fields
when nonblocking lock acquisition fails. That case now accepts only the exact
namespace-only BSON reply or full statistics that match an independent waiting
read. The two engines' waiting results still compare exactly after the existing
physical-storage normalization. Other cases retain their original comparisons.
Raw command/reply bytes are captured before validating this lock-option result.

Validation on fresh copies of the failed-run databases passes all 3,311
registered statistics, phase, lifecycle, range and record-size comparisons,
plus 120 existing expiration/cursor-budget comparisons and all three statistics
Node scenarios. This is 3,431 Python comparisons. Production Rust code did not
change; the executable and its 267-test, strict-Clippy/build evidence are reused
from the read-concern checkpoint with source hashes verified. No new native run
is claimed. The first replay and first broader check attempt remain archived;
their assertions required full collection statistics during lock contention.
Evidence is indexed in `tests/mongodb/metadata_deadline_observations_provenance.json`.

The first read-concern full-run launcher failed on an instrumentation import
before any server or check started. Its 1,791 inputs were verified unchanged.
The corrected version remains an independent frozen run and contains the older
statistics assertions. The new full runner captures statistics replies and uses
this checkpoint's corrected tests. Full-suite expectations remain 1,211,148
Python checks including 24 safety checks and 66 Node scenarios; no full pass is
claimed. Command statuses remain 36 partial and 124 pending, with completion and
inventory-audit flags false. Ordinary read-preference option validation is the
next implementation gap, followed by the remaining command/operator and
operational work in this plan.


### Ordinary read preferences and distinct concern ordering

The ordinary read dispatcher now validates `$readPreference` after generic
arguments and Stable API checks, before command-specific fields and help.
`find`, `aggregate`, `count`, `distinct` and `getMore` share the ordered parser.
The wire decoder retains root and nested duplicates instead of closing valid
frames or silently replacing fields. Unknown preference fields are allowed once;
repeated unknown fields return the reference duplicate-field error. Known
null/undefined optional fields retain the reference omission rules.

All five modes, arbitrary tag-array elements, primary-mode restrictions, hedging,
maximum staleness and `$_isPretargeted` match the captured standalone behavior.
Staleness conversion includes fractional doubles, Decimal128 ties, infinities,
NaN and signed-64-bit bounds. The shared validator now rejects the maximum Int64
value. New native fixtures retain 2,546 typed and 307 raw command/reply pairs.
The phase comparisons also exposed existing expression, query and count error
wording differences; their shared error construction now matches the captures.

The frozen read-concern full run on `c4114e5e3` failed after 66 completed checks
at `distinct_validation`. Its 1,791 inputs and 117 stopped database files were
verified and retained. The independent metadata-timing full run on `0afb2cef9`
reached the same regression after 66 completed checks; its 1,792 inputs and 853
stopped database files were also verified and preserved. Moving concern
validation earlier had made null concerns
precede distinct's command and query errors. Null concerns now validate after
query parsing and before field-path construction, while concern objects keep
their earlier phase. The first candidate run narrowed this regression from 44
to four empty-path combinations; the final run passes all 528 existing distinct
validation comparisons. Raw observations preserve both failed and passing runs.

Validation passes 269 Rust tests, strict Clippy and the executable build.
The final candidate passes 37,323 targeted Python comparisons,
10,204 session comparisons and all 67 official Node scenarios. The two Python
runners share 991 operation comparisons, giving 46,536 distinct comparisons.
Of these, 7,569 are newly registered read-preference checks covering populated,
empty and missing collections, error precedence, raw BSON, OP_MSG flags and
live cursor continuation histories. Evidence is indexed in
`tests/mongodb/read_preference_observations_provenance.json`.

Full-suite expectations are now 1,218,717 Python checks including 24 safety
checks and 67 Node scenarios. These are registered expectations, not a claimed
full-suite pass. Command status remains 36 partial and 124 pending, and both
completion and inventory-audit flags remain false. Replicated routing, hedging
and staleness enforcement remain pending, along with the broader command,
operator, security, topology and operational stages above.


### Wire compression and retained parser gaps

The wire listener now accepts Snappy, zlib and Zstandard OP_COMPRESSED envelopes.
It validates both sizes before allocating, expands one envelope, preserves IDs
and OP_MSG checksums, and compresses replies with the incoming request's codec.
Reply compression does not depend on the negotiated offer list. Ordinary requests
remain ordinary even after negotiation; the selected offer list is retained per
connection. Supported client order and duplicates, absent/null/undefined offers,
empty arrays and invalid offer types match the pinned standalone server.

A separate native helper crate wraps installed C libraries in a safe owned-buffer
API. The adapter retains its unsafe-code prohibition. The existing container
supplies zlib, Snappy and Zstandard; the lockfile adds only the local package and
dependency. A boundary test found that zlib's zero-capacity special case could
hide a one-byte result. Providing the already allocated byte now exposes that
length and rejects the mismatch. Length limits are checked before allocation.

The 383 captured native histories also required legacy reply corrections:
handshake replies use flags 8; non-handshake commands sent to a command namespace
return code 352; removed OP_QUERY/OP_GET_MORE operations return flags 2 and code
5739101. Unknown non-command opcodes are ignored after the minimum body check.
Nested compression is not recursively expanded. The complete legacy audit is
still pending.

The final executable passes 273 Rust tests, formatting, strict Clippy and the
build. Runtime validation passes 2,303 targeted Python checks and 10,204 session
checks, with no shared check functions, plus all 68 Node scenarios. New registered
coverage is 1,786 checks: 383 captured histories, 876 negotiation histories, four
PyMongo compression levels, 487 malformed-transport comparisons, nine message-size
boundaries, 24 command/cursor histories and three maximum-document/batch cases.
The driver proxy retains actual compressed frames in both directions. Large tests
retain the raw compressed frames and hashes/lengths of decoded BSON instead of
duplicating large decoded replies in the capture.

The full damaged-payload probe found 119 cross-server differences among 606
cases. A separate replay proved that every difference also occurs in ordinary
uncompressed messages. They remain explicit parser gaps, with exact replies in
`tests/mongodb/compression_parser_gaps.json`; they are not passing API comparisons.
All 606 cases check compressed/uncompressed transport equivalence on each engine.
The registered passing count is the other 487 cases. Earlier failing native,
reference-harness and differential attempts remain archived. Evidence and exact
source/executable bindings are indexed in
`tests/mongodb/compression_observations_provenance.json`.

Full-suite expectations become 1,220,503 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. The prior
read-preference frozen run remains independent of this change. Command statuses
stay at 36 partial and 124 pending, and completion/inventory-audit flags remain
false. Compression configuration, metrics, full protocol/resource/concurrency
audits and the retained parser gaps remain open, along with the security,
replication and command/operator stages above.


### Structural BSON validation and wire error precedence

A bounded iterative validator now checks BSON before the owned decoder. It
preserves reference error codes and byte-level diagnostic context across invalid
lengths, truncation, booleans, nested documents/arrays, CodeWScope and legacy
messages. Its fixed stack enforces the depth limit; nested encoded lengths do
not drive reads or allocation. OP_MSG parsing now returns the observed command
errors for section failures and checks the checksum after successful parsing.
BSON errors retain their precedence over later sections and bad checksums.

The body, sequence and converted legacy command limits now return the reference
10334 error. Ping, hello and find also enforce the separate internal comment
object limit after their observed argument-validation phases. Protocol commands
share generic metadata/database validation. Hello accepts unknown fields as the
reference does, while ping retains typed unknown-field errors.

Validation passes all 275 Rust tests, formatting, strict Clippy and the build.
The final executable passes 3,144 targeted Python comparisons, 10,204 independent
session comparisons and all 68 Node scenarios. Native captured histories cover
384 structural cases and 228 envelope cases in addition to the existing 383
compression histories. Runtime checks add 54 size boundaries and 84 comment
size/error-order cases. These four wire groups register 750 passing comparisons.

The corruption corpus shrinks from 119 recorded differences to 28. Retained raw
captures prove all 91 removed cases now match and all 28 remaining differences
are unchanged. The 606-case corpus checks transport failures and compares
compressed/plain behavior where decompression succeeds; 578 cases now count as
passing API comparisons. The 28 remaining malformed-name cases stay explicit in
`compression_parser_gaps.json`. Six new accepted legacy BSON representation gaps
remain in `wire_bson_pending.json`, covering non-UTF-8 JavaScript, symbols and
regex text and noncanonical old binary values. They are exercised and excluded
from passing counts, with the original 390-case reference capture preserved.

Earlier failed native assertions, size checks and the stale 119-gap assertion
remain archived with their source and captures. Final source/executable bindings
and artifact hashes are indexed in
`tests/mongodb/wire_bson_observations_provenance.json`.

Full-suite expectations become 1,221,344 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. The frozen
read-preference and compression runs retain their own earlier sources. Command
statuses stay at 36 partial and 124 pending; completion and inventory-audit flags
remain false. Raw field names, legacy value representation, duplicate fields,
dotted sequence/body collisions, other commands' comment limits and the complete
protocol audit remain open alongside the earlier feature stages.


### Legacy BSON values and persistent index format 2

The codec now preserves accepted legacy byte payloads without inventing UTF-8
strings or changing BSON types. The six pending structural cases are resolved;
all 390 structural histories now pass. Storage, updates, matching, sorting,
expression comparisons/type/size and indexed access cover raw JavaScript,
symbols, regexes, CodeWScope, DBPointer and noncanonical old binary. Regex tests
cover invalid UTF-8, option precedence and both aggregation execution modes,
including exact error bytes and preparation/execution phases.

Index keys now retain subtype 2's entire outer payload. A startup migration
updates old cached prefixes in four-entry transactions, preserves links and
ordinals, and durably resumes interrupted work. The native interruption/rollback
test verifies unchanged records and index contents after reopen. An actual old
binary seeds nested identifiers, compound and multikey indexes, and large keys;
the final binary passes 748 read/write/reopen comparisons after a 244-comparison
old binary baseline. The index change is a forward migration.

Validation passes 276 Rust tests, strict Clippy/build, 4,020 new legacy-value
comparisons, 3,150 wire/compression/protocol checks, 10,204 session checks and all
68 Node scenarios. The three Python groups are disjoint and total 17,374 checks.
The 992 upgrade comparisons are separate. The runtime also repeats 390 structural
and 14 protocol checks; those repeats are excluded from the distinct total.

Failed attempts retain their original source and captures. These include the
initial strict client-decoder gaps, reply-wrapper field-order comparison, native
compile and fixture-count mistakes, and regex engine error diagnostics. One
focused native runner selected zero tests; it establishes only Clippy/build,
and the final full native run supplies the 276-test pass. Artifact hashes and
executable/source bindings are in
`tests/mongodb/legacy_bson_observations_provenance.json`.

Full-suite expectations become 1,225,370 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. Earlier
frozen full runs keep their own source and tool copies. Command statuses remain
36 partial and 124 pending, with completion and inventory-audit flags false.
Raw field names, duplicates, dotted sequence collisions, other commands' comment
limits and broader legacy operator semantics remain pending, along with security,
replication, distributed execution and the other feature stages.


### Raw BSON field names and durable byte identity

The owned BSON document now uses byte-preserving `FieldName` keys. Query paths,
expression references and variables, projections, updates, sorting, secondary
indexes and metadata retain the original bytes. Protocol operator matching uses
explicit UTF-8 conversion. Generic client serialization remains strict, while
server serialization preserves accepted raw names.

All 678 new reference histories pass. The previous binary matched 188 and differed
on 490, including 269 unexpected connection closures. The identity histories
keep invalid names and U+FFFD in the same document to detect accidental merging.
Four native tests check codec/spill preservation, expression and query paths,
literal mutation, secondary keys and catalog/document persistence across reopen.
All 606 corruption comparisons pass; the 28 pending malformed-name entries have
been removed with their original observations retained.

Validation passes 280 Rust tests and formatting, strict Clippy and build checks.
Distinct passing Python checks total 29,628: 678 new raw-name histories, 3,178
wire/compression/protocol checks, 10,204 session checks and 15,568 semantic checks.
Repeated protocol checks and the repeated corruption run are excluded. All 68
Node driver scenarios pass. Adding the native reopen test leaves the production
executable byte-identical, so all runtime evidence applies to the final binary.
Source manifests, executable hashes and failed attempts are recorded in
`tests/mongodb/raw_field_name_observations_provenance.json`.

The additional 120-case search-metadata command group fails on 24 planCacheClear
requests because the parser rejects the driver's implicit lsid. The previous
committed binary reproduces the same mismatch. The group remains registered,
without changing its comparison or counting its successful subset as a pass.
Next, integrate that command with the existing session validation and cache.

Full-suite expectations become 1,226,076 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. The four
earlier frozen full runs retain their original source and tools. Command statuses
remain 36 partial and 124 pending; completion and inventory-audit flags stay false.
Raw-name diagnostics in other parsers, automatic index names, duplicates, dotted
sequence collisions, comment limits, security, replication, distributed execution
and the other feature stages remain unfinished.


### Plan-cache session validation and activity

Removed planCacheClear's obsolete rejection of lsid and transaction fields after
shared session validation. Ordinary sessions now clear plans, null transaction
fields act as omitted values, and standalone transaction requests still fail
before command execution. Read-concern validation uses the shared local-concern
parser. Namespace-type, Stable API, write-concern and negative maxTimeMS errors
now match the captured reference messages.

All 336 new cases pass: 312 metadata/error-order histories and 24 session-activity
checks. The baseline matched 240 and differed on 96. The previously recorded
24 mismatches in the 120-case search-metadata command group are resolved. Existing
coverage passes 641 ordinary and 24 raw cache-validation cases, 240 cache/cursor
lifetime cases and 144 search-metadata reads. The registered session suite passes
10,228 checks, including the 24 new activity cases. With 14 protocol checks and
that overlap excluded, distinct targeted Python passes total 11,723.

All 280 Rust tests, formatting, strict Clippy/build and 68 Node scenarios pass.
The Node session scenario now clears plans with implicit and explicit sessions.
Captured before/after replies, source/executable bindings and closed artifacts
are indexed in `tests/mongodb/plan_cache_session_observations_provenance.json`.

Full-suite expectations become 1,226,412 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. Earlier
frozen runs retain their original sources, including their session gap. Command
statuses remain 36 partial and 124 pending, with completion and inventory-audit
flags false. Other plan-cache options, deadlines, duplicate fields, complete plan
families, security, replication and distributed execution remain unfinished.


### Plan-cache deadlines, ordered metadata and duplicate fields

PlanCacheClear now uses ordered generic metadata parsing before session
attachment, while its BasicCommand options retain their first occurrences.
The wire decoder preserves original duplicate fields for this command. Parsing
matches null handling, type-before-duplicate errors, clock metadata, nested
read concerns, read preferences, help precedence and the first original database
field. Positive maxTimeMS uses the shared operation deadline and gate interruption.
A native contention test verifies expiration without cache mutation, followed by
a successful clear with a positive budget.

All 1,536 new reference histories pass: 342 deadlines, 814 generic metadata and
380 duplicate-field cases. The baseline matched 422 and differed on 1,114,
including 380 connection closures. The first capture helper could not record
closures; its failed attempt remains preserved. A generator correction keeps the
command name first, and an extension adds 30 clock-duplicate cases. The first
native attempt passed all tests but failed a Clippy style check. A later runtime
attempt exposed 76 remaining errors; the final build resolves them. No comparator
rules were relaxed to obtain passing results.

Validation passes all 281 Rust tests, formatting, strict Clippy/build and 68 Node
scenarios. The targeted runtime passes 2,647 checks, the registered session suite
10,228 and the cache-lifetime run 254. Excluding 14 repeated protocol checks gives
13,115 distinct targeted Python passes. All 240 cache/cursor lifetime histories
now clear plans with positive maxTimeMS; the explicit-session Node scenario also
uses a positive budget. Captures, failed attempts, executable/source bindings and
closed artifacts are indexed in
`tests/mongodb/plan_cache_metadata_observations_provenance.json`.

Full-suite expectations become 1,227,948 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. The five
earlier frozen full runs retain their original sources. Command statuses remain
36 partial and 124 pending; completion and inventory-audit flags remain false.
Remaining plan-cache work includes nested query duplicates, broader generic and
namespace validation, comment bounds, nonbinary collations, complete plan
families, resource/failure audits, security, replication and distributed execution.


### Plan-cache namespace validation phases

Added 1,116 reference histories covering database and collection names, byte
length boundaries for Unicode names, reserved/dollar names, help, Stable API,
read/write concerns, deadlines and transaction/session errors. The baseline
matched 981 and differed on 135. Earlier exploratory probes covered 354 and
1,062 cases; the final probe also distinguishes leading-dot errors from embedded
null errors when both occur. The registered case generator matches that final
probe, and all captures and scripts remain preserved.

PlanCacheClear now validates database names and collection prefixes after shared
session validation, before help and run-time options. Empty collection names
remain a later validation step. The command returns exact reference diagnostics.
Read lookups for dollar-containing database names return an absent namespace
without invoking catalog creation's stricter checks.

All new histories pass. Validation passes 281 Rust tests, formatting, strict
Clippy/build, 3,763 targeted runtime checks, 10,228 registered session checks and
68 Node scenarios. The distinct targeted Python total is 13,991. This increment
does not recount the preceding binary's 240 cache-lifetime histories; the native
deadline and cache-preservation test remains in the current passing Rust suite.
Evidence is indexed in
`tests/mongodb/plan_cache_namespace_observations_provenance.json`.

Full-suite expectations become 1,229,064 Python checks including 24 safety checks
and 68 Node scenarios. These are expectations, not a full-suite pass. Command
statuses remain 36 partial and 124 pending, with completion and inventory-audit
flags false. Arbitrary-byte namespaces and remaining namespace lifecycle audits,
nested query duplicates, comment bounds, collations, plan families, security,
replication and distributed execution remain unfinished.


### Regex UTF-8 validation and execution errors

The large-subject regression investigation found that the Rust PCRE wrapper
revalidated the remaining UTF-8 input on every match. Added a safe `&str` entry
point in a vendored copy of the exact pcre2 0.2.11 release. It checks character
boundaries before skipping PCRE's redundant validation. Invalid input bytes and
invalid start boundaries retain the original checked API. The wrapper's capture
values remain byte slices, including patterns containing `\C`.

The new wrapper tests compare captures and errors at all byte offsets across
ASCII, Unicode, empty strings, NUL, anchors, lookbehind and byte-splitting
patterns in UTF and byte modes. All 26 wrapper tests and the 281 server and
compression tests pass. Formatting, strict Clippy and the locked build pass.

Added 1,740 reference histories covering stored and literal valid/malformed
string bytes with all three regex expressions in project and group execution.
The previous binary and the first optimized binary produced identical replies,
including 1,044 error-message differences. The final candidate fixes those
diagnostics, and all histories now pass without relaxing the comparator.
Existing regex semantics, matching, scopes, writes, raw strings and legacy BSON
regressions bring the distinct targeted Python total to 102,679 after excluding
28 repeated protocol checks. All 68 Node scenarios pass.

The focused wrapper benchmark preserves counts and capture checksums at ten
paired ASCII/Unicode sizes. At 96,000 matches over 224,000 UTF-8 bytes, repeated
validation took 11.36 seconds and the new API took 18.26 milliseconds. These are
wrapper measurements, not server throughput. The initial linker and unavailable
JIT attempts are retained along with the successful diagnostic probes, upstream
archive, patch, source manifests, test captures and binaries. Evidence is indexed
in `tests/mongodb/regex_utf8_observations_provenance.json`.

The deferred 60 large-subject and 36 capture-allocation comparisons now pass
on the final regex candidate. Exact captured cases and cursor traces match the
reference, bringing that candidate's distinct targeted total to 102,775. This
comparison is bound to the regex binary, not subsequent checkpoints. Full-suite expectations become 1,230,804 Python checks including
24 safety checks and 68 Node scenarios, not a full-suite pass. Command statuses
remain 36 partial and 124 pending; completion and inventory-audit flags remain
false. Remaining expression dependencies, complete error/resource/optimizer
audits, security, replication and distributed execution are unfinished.


### Client address diagnostic

Added `whatsmyuri` using the active connection's stored peer address. The command
shares ordered request metadata validation with the existing diagnostics, while
retaining its own transaction validation and help text. It rejects document
sequences at the reference phase. The TCP decoder preserves duplicate fields
for this command. Embedded calls without a remote address return an explicit
internal error.

All 537 initial reference cases failed on the baseline because the command was
unknown. The first implementation passed those cases; a further 144 wire
histories found 28 document-sequence differences. The final implementation fixes
them. The wire histories cover checksums, moreToCome, subsequent commands on the
same socket, sequence validation order and all three supported compressors.
Fourteen session-activity histories check attachment before later command errors.
The raw tests assert every successful address against the socket before
normalizing the ephemeral port. Node tests check stable addresses with one pooled
connection and distinct addresses for separate clients.

All 309 Rust tests, formatting, strict Clippy/build and 68 Node scenarios pass.
The registered session suite passes 10,923 checks. A separate runtime passes 695;
681 command/wire histories overlap with the session suite, leaving 10,937
distinct targeted Python passes. Captures, the first wire failure, the fixture
label correction, source bindings and binaries are indexed in
`tests/mongodb/whatsmyuri_observations_provenance.json`.

Full-suite expectations become 1,231,499 Python checks including 24 safety checks
and 68 Node scenarios, not a full-suite pass. Frozen earlier full runs continue
with their original sources. The command inventory now has 37 partial and 123
pending entries; completion and inventory-audit flags remain false. IPv6
transport, remaining generic arguments, wider resource/concurrency validation,
security, replication and distributed execution remain unfinished.


### Find explanations

`explain` supports find plans for natural collection scans, literal direct `_id`
lookups and empty results. It shares find parsing and execution, reports the
normalized predicate and actual stage structure, and supports `queryPlanner`,
`executionStats` and `allPlansExecution`. Query-planner requests do not scan data.
Execution counters measure document/key reads and rows through skip, projection
and limit. Later execution failures retain prior result counts and report their
error in execution statistics. Explain bypasses the plan cache and does not
register a client cursor.

Ordered outer validation, nested find field types, help, concerns, API/session
inheritance, command echo and wire document-sequence rejection follow captured
MongoDB 8.0.38 behavior. A captured catalog recognizes 287 reference command names
for error routing; recognition does not imply implementation.

Validation passes 312 Rust tests, formatting, strict Clippy/build, 4,267 targeted
Python checks and 69 Node scenarios. The new explain coverage has 2,426 registered
Python checks. Comparisons preserve predicates, stage structure, result/read
counters, errors and echoed commands. They accept the general projection stage
used by Mako and check timing types without requiring equal timings. Raw replies
are retained. Evidence is indexed in
`tests/mongodb/explain_observations_provenance.json`.

Index, branch, trial and blocking-sort plan explanations remain unsupported, as
do explanations for commands other than find. Full nested-option/raw-BSON,
namespace, UUID, query normalization, resource, cancellation and concurrency
audits remain open. Hashes, server metadata and detailed works/yield/spill metrics
are unfinished. `explain` remains partial. Full-suite expectations are 1,233,925
Python checks including 24 safety checks and 69 Node scenarios; this is not a
full-suite pass.


Retained attempts include the initial 312-case baseline, a 1,500-case find probe,
the candidate continuation after its first duplicate-field transport failure,
and 770 nested-find reference cases. The first full find comparison exposed
redundant expression rewrites in physical filters and projection/limit ordering;
the envelope run exposed unknown-command duplicate handling. The nested probe
found 333 typing, help-precedence, ignored-inner-metadata and comment-echo
differences. Those cases pass in native/runtime v5. Native v2's strict-lint
failure and v4's compile failure remain preserved along with their source inputs.

The inventory now has 38 partial and 122 pending commands. Completion and the
inventory-audit flags remain false. Earlier frozen full runs retain their own
source and expected counts; they are not evidence for this new implementation.


### Blocking-sort explanations

Find explain now supports blocking sorts over natural collection scans. The plan
reports the sort pattern, memory bound and absorbed skip-plus-limit bound.
Counters measure the collection input, sorter output, skip and projection rows,
including prior rows when a later filter or projection fails. Sort spill counts
and written bytes come from actual temporary runs. A native test checks those
counters with a small spill threshold.

Field-only projections that preserve every sort value move before an unbounded
sort, including supported dotted paths. A limit keeps projection after the sort;
skip alone does not. Ordinary find and explain share this execution order. The
new checks include 72 ordinary find histories across array and numeric paths to
verify output order, projections, errors and cursor batches.

Validation passes 313 Rust tests, formatting, strict Clippy/build, 8,254 targeted
Python checks and 69 Node scenarios. New registered coverage is 3,303 Python
checks: 1,647 sort cases, 1,296 projection-option combinations, 216 path plans,
72 ordinary find histories and 72 large skip/limit boundary cases. The latter
retain the reference's signed representation of an overflowing combined bound.
The original projection-error probe used tied sort
keys; its raw observations remain preserved. The regression case adds a unique
identifier tie-breaker so the number of rows before an error is deterministic.

One earlier envelope comparison hit a legitimate reference timeout with a
1.5 ms parsing budget. Four valid numeric parsing budgets now allow 60 seconds,
retaining their BSON types and fractional shape. Recapturing all 389 envelopes
produced identical reply BSON to the previous fixture. The failure and both
fixtures remain recorded in `tests/mongodb/explain_sort_observations_provenance.json`.

Index and competing-plan explanations, other explained commands, broader sort
resource/cancellation/concurrency checks, total-data-size and works/yield metrics,
server metadata and full option/raw-BSON audits remain open. Spill counters are
Mako measurements; their representation and thresholds need further comparison
with MongoDB. Full-suite expectations are 1,237,228 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. The inventory remains
38 partial and 122 pending commands, with completion and inventory audit false.


The first native attempt failed on a missing trait import. Native v2 passed, and
its runtime passed 6,209 checks, including all 1,647 initial sort cases. Its two
failed groups retain raw evidence: the short-budget timeout above and 168
projection placement differences. Native/runtime v3 fixes those cases and adds
the path checks, which found 46 differences only in the numeric-field ambiguity
message. Native/runtime v4 adds the reference field/array diagnostic and passes
the path and ordinary-find checks. Closed binary artifacts were copied to the
archive volume, hash-verified and replaced with links at their original paths;
relocation manifests preserve every path and digest. Existing frozen full runs
continue independently and are not evidence for this checkpoint.


### Equivalent point-query explanations

Explain now reduces a single `_id` equality inside `$eq`, `$and`, `$or` or a
one-value `$in` before selecting a direct lookup when there is no sort, hint or
skip. The reduction inspects the small predicate tree without cloning unrelated
queries. The ordinary find path is unchanged by this reduction.

A projected nonliteral equality reports a general projection over `FETCH` and
`IXSCAN`, with actual document/key counters and the identifier index's metadata.
Point bounds use the BSON diagnostic representation and retain original numeric
and BSON types. Literal point queries retain their previously supported fast
plan behavior, including their sort shortcut.

All 558 new Python cases pass: 144 equality-form cases and 414 cases across 23
BSON values, three collection states, three verbosity levels and projected or
unprojected results. Validation passes 8,812 targeted Python checks, 313 Rust
tests, formatting, strict Clippy/build and 69 Node scenarios. The driver checks
both fast and projected point plans. Comparisons now include index metadata and
bounds, check command echoes as exact BSON, and encode exotic scalar values into
stable comparison tokens so NaN and other BSON types retain reproducible captures.

The initial candidate passed the previous 8,254 checks but had 24 projected-plan
differences; the second native/runtime version fixes them. The broader 972-case
index probe remains exploratory. Captures, failed attempts and source/binary
bindings are indexed in `tests/mongodb/explain_point_observations_provenance.json`.

Range, hinted, secondary, covered and competing index plans, remaining sorted or
skipped point variants, full BSON/resource/normalization audits and other
explained commands remain unfinished. Full-suite expectations become 1,237,786
Python checks including 24 safety checks and 69 Node scenarios, not a full-suite
pass. The inventory remains 38 partial and 122 pending commands, with completion
and inventory audit false.


### Identifier scan explanations

Explain now describes identifier scans with explicit hints, numeric ranges,
forward or reverse order, residual document filters, projections and blocking
sorts. It renders the chosen intervals and retains BSON types for endpoints
supplied by the query. Single-key bounds use forward scans. Bounds whose generated endpoints
cannot yet be rendered return an explicit unsupported error.

Exact identifier scans now skip index keys before fetching documents. This also
avoids unnecessary reads in ordinary find scans. Residual predicates and blocking
sorts retain their required document reads. Explained point queries with a skip
consume the index key and report `FETCH -> SKIP -> IXSCAN`. Counters measure keys
delivered by the index and actual document reads, including reads needed to
reconstruct long index keys. They do not invent MongoDB's physical work counts.

All 3,186 new Python checks pass: 720 remaining point forms, 1,224 hinted/range
cases and 1,242 hinted BSON-value cases. Validation passes 29,495 targeted
Python checks, 314 Rust tests, formatting, strict Clippy/build and 69 Node
scenarios. Passing ordinary identifier, hint, point-plan, pagination and large-key
checks are included. Driver checks cover both scan directions, limits and skipped points.

The broader identifier-range group found one existing aggregate cursor-exhaustion
difference. An empty OR branch reduced to an identifier equality needs an extra
empty getMore in Mako. All 432 empty-rewrite cases were repeated against the
preceding point binary and reproduced the same single difference. The main run
therefore remains failed, with 28,615 passing checks counted separately. The
pagination and large-key checks that followed that failure ran separately on the
same final binary. Successful subgroups inside the failed range group are not
included in the passing total. This cursor behavior remains a tracked follow-up.

The first candidate passed the prior 8,812 checks. It exposed 276 point and 168
range differences involving skip placement, single-key direction and redundant
fetch predicates. The final candidate fixes them. The second native attempt passed all tests but
strict Clippy rejected two scan helpers that now have only test callers; the
third build limits those helpers to tests and passes the strict check. Raw captures, native
attempts and driver attempts remain recorded in
`tests/mongodb/explain_identifier_observations_provenance.json`.

Typed range boundaries beyond the implemented endpoints, full index-bound and
residual-filter audits, secondary and covered plans, branch/trial plans, other
explained commands and complete resource/cancellation/concurrency validation
remain open. Disjoint scans can perform different amounts of index work than
MongoDB; their statistics need broader comparison. Full-suite expectations are
1,240,972 Python checks including 24 safety checks and 69 Node scenarios. This is
not a full-suite pass. The inventory remains 38 partial and 122 pending commands,
with completion and inventory audit false.

The older read-preference full run stopped after 474 passed groups with three
delete-expression differences in `expression_set_matches`. A separate run of
all 21 cases reproduced those differences on the preceding point checkpoint.
An expanded 1,080-case probe found 300 reply differences across delete,
update and find-and-modify, including diagnostic text. All probes use the preceding
point binary. The failure captures and frozen database are preserved. The remaining frozen
full runs are independent evidence for their own source snapshots.


### Write-expression error order

Delete and update scans now clear expression caches after optimizing their query.
Delete also clears the original matcher before it is copied, so a staged row
that changes across a transaction yield is rechecked without stale cached
operands. These changes preserve evaluation order and errors in set expressions.
The first-operand error for `$setIsSubset` now includes MongoDB's exact type
diagnostic.

The 1,080 new comparisons cover delete one/many, update one/many and find-and-modify
remove/update across collection states, selectors and hints. Complete decoded
BSON replies match MongoDB 8.0.38; raw command/reply bytes are retained. They fix
the 300 differences found by the baseline probe. All 21 original regression cases
also pass, including the three failures from the older read-preference full run.
Tests verify failed writes preserve documents and collection existence. A native
test changes a staged document across a real transaction boundary and checks
that a recheck error preserves both the row and WAL position.

Validation passes 74,313 distinct targeted Python checks, 316 Rust tests,
formatting, strict Clippy/build and all 69 Node scenarios. The initial Python
runner incorrectly replaced imported expression executors and a four-argument
capture hook with a two-argument recorder. Its 11 failed groups were rerun on the
same binary with corrected hooks; the failed attempt remains in the evidence.
The 14 repeated protocol checks are counted only once. Source manifests and
captures are recorded in `tests/mongodb/write_expression_cache_observations_provenance.json`.

Full-suite expectations are 1,242,052 Python checks including 24 safety checks
and 69 Node scenarios. This is not a full-suite pass. The aggregate empty-branch
cursor-exhaustion difference remains open, as do the broader command, optimizer,
error, resource, security, replication and distributed audits. Inventory status
remains 38 partial and 122 pending commands; completion and inventory audit are false.


### Aggregate equality cursor exhaustion

An unprojected aggregate match can now recognize a single identifier equality
after singleton OR/membership normalization and removal of empty membership
branches. With an opening batch size of zero, getMore closes the cursor when
it returns that row. The inspection does not rewrite the matcher, fold computed
predicates or infer an equality from contradictory or converging range bounds.
It shares the existing BSON eligibility rules for identifier shortcuts.

The new path applies without a hint or source sort. Projection, sort and hint
controls retain their previous behavior. This resolves the earlier
`range_empty_rewrites` failure. Both the original 432-case group and the complete
15,952-case identifier-range suite pass on this candidate.

All 4,032 new comparisons pass: 1,440 predicate/plan combinations and 2,592
combinations spanning 24 BSON identifier values. Baseline probes found 12 and
69 cursor-trace differences respectively. Null was already correct. The tests
retain raw commands and every initial/getMore reply, compare document BSON,
namespace and cursor liveness, and verify that stored documents are unchanged.
The native regression also checks that inspecting the predicate preserves its
serialized form and does not broaden eligibility to expressions or ranges.

Validation passes 31,076 targeted Python checks, 317 Rust tests, formatting,
strict Clippy/build and all 69 Node scenarios. The Node driver checks that the
first getMore returns the row with a zero cursor ID for all three rewritten
point forms. Evidence is recorded in
`tests/mongodb/aggregate_point_observations_provenance.json`.

Full-suite expectations are 1,246,084 Python checks including 24 safety checks
and 69 Node scenarios. This is not a full-suite pass. General optimizer,
plan-specific cursor, command, error, resource, security, replication and
distributed audits remain open. The inventory remains 38 partial and 122 pending
commands, with completion and inventory audit false.

The older compression and wire-BSON full snapshots stopped after 481 and 485
passed groups at the set-expression write regression fixed in the preceding
checkpoint. Their failures and stopped databases remain preserved. All 1,816
and 1,822 frozen input files respectively were verified against their manifests.
Those historical full runs remain failed.


### Command discovery

`listCommands` now reports the 40 canonical commands with handlers in this
standalone endpoint, including `isMaster` and discovery itself. With
`enableTestCommands=true`, it also reports `refreshLogicalSessionCacheNow`.
Descriptors retain the pinned reference's help, authentication requirement,
secondary eligibility, admin-only flag and Stable API arrays. These descriptors
describe command contracts; command presence does not claim that all its options
are implemented. The compatibility inventory tracks those gaps separately.

The response lists this server's implemented commands. The pinned reference
lists 287 commands by default and 323 with test commands enabled. Tests assert
the exact Mako command set, compare every descriptor as BSON and retain complete
raw replies. They select the same implemented entries from the reference and
sort the command-name map for comparison. Error and help replies remain exact.

The 647 new registered comparisons cover 537 request envelopes, 96 persistent
wire/checksum/document-sequence cases and 14 session-effect cases. They check
Stable API exclusion, generic metadata, error precedence, namespace validation,
transaction rejection, test-command discovery and session attachment. Validation
passes 3,325 distinct targeted Python checks, 318 Rust tests, formatting,
strict Clippy/build and all 69 Node scenarios. Repeated protocol checks are
counted once. The Node driver also verifies discovery through an explicit session.

One initial runtime comparison differed at a positive 1 ms deadline: MongoDB
returned its exact `MaxTimeMSExpired` reply while Mako returned the catalog.
An earlier reference capture returned the catalog for the identical BSON
command, and 400 repeated deadline calls per endpoint all returned the catalog.
The four positive integer deadline cases now independently validate either the
complete verified catalog or the exact timeout reply. Other cases remain strict.
The repeated timing probe is separate evidence and is excluded from the passing
matrix count. Production code did not change between the second and third
builds; only the native and Python deadline assertions changed.
The rebuilt binary is byte-for-byte identical to the second build. Only the
affected envelope group was repeated. Frozen input hashes and Python syntax trees
verify that all reused wire/session checks and Node drivers are unchanged.

The first native attempt hit Rust's macro recursion limit while constructing the
catalog. The implementation now inserts entries individually, without increasing
the crate's recursion limit. All failed attempts, reference captures, timing
evidence and final runs remain recorded in
`tests/mongodb/list_commands_observations_provenance.json`.

Full-suite expectations are 1,246,731 Python checks including 24 safety checks
and 69 Node scenarios. This is not a full-suite pass. The frozen aggregate-point
full run belongs to the preceding commit and expects 1,246,084 checks; its results
must not be attributed to this discovery implementation. Remaining authentication,
replication/topology registration and complete wire, cancellation, resource and
concurrency audits remain open. Inventory status is now 39 partial and 121 pending
commands, with completion and inventory audit false.


### Equality joins and foreign pipelines

`$lookup` now runs equality joins, foreign pipelines, correlated `let` bindings
and nested joins. Missing local and foreign fields match as null; local arrays,
numeric path components and regex equality use the ordinary query matcher.
The `as` path overwrites the destination and replaces nonobject intermediate
fields with objects. Foreign `$documents` sources work inside `$lookup`.
Outer collectionless `$documents` aggregation is supported by the later document-source checkpoint below.

Foreign pipelines are parsed when the aggregate command opens. Optimization and
binding evaluation wait for an outer input document, preserving empty-source
and zero-batch error timing. Storage reads occur after source visitors release
their transaction borrow, including joins after blocking and expanding stages.
Read-only foreign namespace resolution accepts names that collection creation
rejects. Shared expression errors now include the `$size` operand type and the
unknown projection operator name.

The broader regression run also reproduced seven existing source-buffering
differences on the parent commit. Inclusion projections now populate included
field caches before computed expressions copy `$$ROOT`, restoring the measured
4 MiB cursor-buffer boundaries. The original 138 source-memory cases and a new
native boundary test cover the fix. An initial baseline capture failed to encode
a Decimal128 test label in the later type matrix; a separate corrected capture
passed those 66 cases on the parent binary. That capture failure was in the
test runner, and its original failure is retained.

The 3,537 registered comparisons cover 2,412 envelopes, 432 equality matrices
and 693 foreign-pipeline cases. They retain complete request/reply BSON, outer
document order, namespaces, cursor liveness and error replies. Only unsorted
foreign arrays in the equality matrix are compared as complete BSON multisets.
The reference itself changes those arrays' order in 67 cases across indexes and
join plans; no foreign documents or duplicates are discarded. Explicit foreign
sorts retain order. An independent 702-case reference probe validates the local
value extraction model. Its 156 distinct inputs and 201 validation specifications
also have native fixtures.

Validation passes 40,353 targeted Python checks, 321 distinct Rust tests,
formatting, strict Clippy/build and all 69 Node scenarios. The Node driver now
checks equality and correlated joins with one-document cursor batches under
ordinary and Stable API clients. The three focused native checks are counted once.
All initial failed attempts and subsequent passing captures are retained in
`tests/mongodb/lookup_observations_provenance.json`.

Support remains partial. Separate reference probes cover 108 foreign-lifetime
cases, 32 correlated/uncorrelated cache cases, 36 resource cases and 163 query-plan cases. These are
not candidate passes or registered coverage. Foreign-result caching, selected
index and collection dependencies, lookup/unwind coalescing, large intermediate
documents, exact memory/output limits and optimizer-specific cursor behavior
are the next implementation work. Broader validation, namespace, raw BSON,
collation, views, distributed execution and cancellation audits remain open.

Full-suite expectations are 1,250,268 Python checks including 24 safety checks
and 69 Node scenarios. This is not a full-suite pass. Older frozen full runs
remain attributed to their own source commits. Command inventory counts remain
39 partial and 121 pending; 16 aggregation stages are partial and 31 pending.
Completion and inventory audit remain false.


## Shared foreign intermediates and lazy document sources

Foreign pipelines now return shared expression values to `$lookup`, delaying
BSON serialization until client output. Groups, projections, nested joins and
`$documents` can produce documents above 16 MiB when later stages reduce them.
The lookup collector checks each returned value before requesting another;
foreign `$documents` arrays no longer materialize every element as BSON first.

`$documents` root validation participates in pipeline ordering. An early limit
does not consume later invalid elements, and skips can move before root
validation. Nonarray operands and invalid elements now retain the reference's
error codes, diagnostics and aggregate/getMore timing. The external producer
stops requesting input after a limit while preserving pending expansions.

The 192 new exact reply comparisons cover source shapes, invalid elements,
limits, skips, filters, counts, three batch sizes and large foreign groups,
projections, document sources and nested joins. Native tests also verify shared
value identity and the separate BSON output boundary. Validation passes 40,545
targeted Python checks, 323 distinct Rust tests, formatting, strict Clippy/build
and all 69 Node scenarios; six focused native repeats are excluded from the
distinct count. Evidence is in
`tests/mongodb/lookup_intermediates_provenance.json`.

An additional 88 reference-only cache probes show that an uncorrelated prefix
can be cached before correlated projections. Match reordering, lexical variable
scope and even unreachable variable references affect cache placement. Unused
let bindings still evaluate on later outer rows. These probes are not candidate
passes. Caches, collection/index pins, lookup/unwind coalescing, exact resource
accounting and output diagnostics, outer collectionless aggregation and the
remaining compatibility audits are still open.

Full-suite expectations are 1,250,460 Python checks including 24 safety checks
and 69 Node scenarios, not a full-suite pass. The frozen full run of parent
`6591954ee1db0b4d1b89c07c0d8816b21e165016` retains its own source and results.
Its first run stopped when a capture filename was reused inside session tests;
the failed run is retained, and a separately frozen retry uses numbered capture
files with the same source archive and binary.
Command and stage status counts are unchanged; completion and inventory audit
remain false.


## Uncorrelated foreign-result caches

`$lookup` now retains deterministic uncorrelated foreign pipeline results
across outer rows and cursor batches. Parsed local-variable slot identities
distinguish references from lexical shadowing and `$literal` text; references
in dead branches still prevent whole-result caching. Let bindings evaluate
on every outer row, including unused bindings after a cache has been filled.

A first correlated nested `$lookup` can reuse the preceding collection cursor's
input rows while rerunning its nested join. This input cache records consumed
shared values, becomes reusable only after source EOF, and starts replay only
for the next outer row. Incomplete and oversized builders are abandoned. Both
cache forms release retained values when their owning stage drains or a later
limit disposes it. General uncorrelated pipeline-prefix caching remains open.

The 112 new comparisons cover 32 foreign mutation cases and 80 scope/binding
cases, including inserts, updates, deletes, drops, recreation, zero/one-document
initial batches, nested shadowing and correlated `$documents`. Full request
and reply BSON is retained. Comparisons preserve result BSON types and order,
cursor namespaces and liveness, and decoded error objects; no foreign-array
normalization is applied. The parent binary has 34 differences. The first
candidate fixes 30; the input cache fixes the remaining four nested-join cases.
All failed baseline and candidate captures remain retained.

Validation passes 40,657 targeted Python checks, 324 distinct Rust tests,
formatting, strict Clippy/build and all 69 Node scenarios. Four focused native
repeats are excluded from the distinct count. Existing Node scenarios now also
insert a foreign row between batches of an uncorrelated join under ordinary and
Stable API clients. Evidence is recorded in
`tests/mongodb/lookup_cache_observations_provenance.json`.

Separate reference probes retain 88 prefix-cache cases, 30 initially missing
foreign collection cases, 336 dependency-lifetime cases and 28 corresponding
plans. They are not blanket candidate passes. They show that eligible basic
joins pin missing/existing collection identity and selected indexes, while
buffered query-prefix output can release those dependencies before the outer
cursor ends. Basic hash/index/nested-loop plans and their buffering/dependencies,
general prefix caches, exact cache memory boundaries and interruption handling,
lookup/unwind coalescing and the remaining resource/semantic audits are open.

Full-suite expectations are 1,250,572 Python checks including 24 safety checks
and 69 Node scenarios, not a full-suite pass. Frozen older full runs remain
attributed to their own sources. Inventory counts are unchanged: 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Foreign pipeline prefix caches

Correlated `$lookup` pipelines now retain an uncorrelated prefix after stage
movement and before expression folding. Parsed variable references follow stage
movement and match merging. An internal cache boundary retains consumed shared
values, completes only when its upstream stages reach EOF, and replays those
values for later outer rows. Correlated suffixes rerun with the current bindings.
Cache input keeps fields required by later bindings, including conditional
branches that were unused for the first row. A prefix limit can complete the
cache; a suffix limit that stops consumption abandons an incomplete cache.

Independent sorts can move before a lookup when none of their paths intersect
its output path. This replaces the previous narrow input-cache rule. New probes
show that the earlier sorted nested-lookup cases cached because their sort could
move ahead of the join; a first correlated nested lookup without that movable
sort must reread foreign rows. The new implementation handles both behaviors.
A cached whole-result lookup also checks interruption before returning a hit.

The new 160 comparisons cover sorts, filters, limits, projections, sets, groups,
unwinds, dead variable branches, empty matches, zero skips, conditional field
dependencies and nested joins. Inserts, updates, drops and recreation occur
between zero/one-document initial batches and subsequent cursor reads. All 61
parent-binary differences are resolved. Full request/reply BSON is retained;
result BSON/order, cursor namespace/liveness and decoded error objects are
compared without normalizing foreign arrays.

Validation passes 40,817 targeted Python checks, 325 distinct native tests,
formatting, strict Clippy/build and 69 Node scenarios. The 286-check focused run
and three repeated native checks are excluded from distinct totals. The native
EOF/disposal test also verifies that replay avoids requesting more source rows.
Evidence is in `tests/mongodb/lookup_prefix_observations_provenance.json`.

Basic join plans, query-prefix buffering and collection/index dependencies,
lookup/unwind coalescing, exact resource boundaries and wider cancellation
coverage remain open. Correlation flags for split match clauses are conservative;
clause-level dependency tracking and foreign `$documents` prefix caches need
further work. A separate 96-case exploratory matrix retains 19 differences in
these areas; it is excluded from passing and registered-check totals. Views,
nonbinary collation, distributed execution and the wider
compatibility inventory are also incomplete.

The registered full-suite expectation is 1,250,732 Python checks including 24
safety checks and 69 Node scenarios. This is not a full-suite pass. Older frozen
runs remain attributed to their own commits. Inventory counts remain 39 partial
and 121 pending commands, 16 partial and 31 pending aggregation stages; complete
and inventory_audited remain false.


## Lookup dependencies and document-source prefix caches

Split match clauses now retain their own variable dependencies during stage
movement. The matcher inspects bound references before expression folding;
lexically shadowed locals retain separate slot IDs. Independent clauses can
cross a projection, unwind or lookup without making an uncorrelated prefix
appear correlated. Matches can move before a lookup when their dependencies
do not intersect its output path, including partial movement of mixed filters.

Constant foreign `$documents` sources now participate in prefix caching.
Replay uses retained prefix values and skips source evaluation and producer
reads. A source operand that reads the lookup's own bindings disables prefix
caching. Let bindings still evaluate for every outer row. Cache replay checks
interruption even when a correlated filter folds away and leaves only a count;
a deterministic native test verifies that an expired operation consumes no
cached rows and does not increment the count.

All 96 new dependency comparisons now match MongoDB, resolving the 19 differences
captured against the preceding checkpoint. The first candidate resolved those
cases but exposed four differences for a document-source pipeline whose filter
could move before its nested lookup. Adding that movement resolves all four.
The failed baseline and first candidate retain their source snapshots and full
request/reply captures. Returned BSON/order, cursor namespace/liveness and
decoded error objects are compared without normalizing foreign arrays.

Validation passes 40,913 targeted Python checks, 326 distinct native tests,
formatting, strict Clippy/build and 69 Node scenarios. The 382-check focused run
and three repeated native checks are excluded from distinct totals. Evidence
is recorded in `tests/mongodb/lookup_dependencies_provenance.json`.

A separate 64-case reference resource matrix shows that eligible basic joins
accept local key arrays of 17 through 80 MiB, while classic and pipeline forms
reject their BSON construction with code 10334. The 15/16 MiB cases pass all
captured forms. The current binary retains 36 differences in classic/pipeline
size rejection and expression diagnostics. This exploratory group is excluded
from passing and registered totals. These cases require distinguishing basic
joins from classic execution. Basic join plans, query-prefix buffering and
collection/index dependencies remain incomplete. Another 34 reference cases
distinguish stage eligibility, including grouped inputs and lookup/unwind
coalescing. Exact boundary/depth/diagnostic handling,
lookup/unwind coalescing and the broader optimizer and compatibility audits
remain incomplete.

The registered full-suite expectation is 1,250,828 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Older frozen runs
remain attributed to their own commits. Inventory counts remain 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Lookup local-key construction and BSON diagnostics

Lookup parsing now preserves the difference between an omitted pipeline and an
explicit empty pipeline. Basic equality joins without numeric path components
can consume local keys without the classic BSON construction limit. Residual
stages before lookup, unwind on its joined path, and explicit foreign pipelines retain
the classic limit. Direct native group output remains eligible; the captured
sort, limit, projection, set, replacement, match and unwind variants are
classified after stage movement and removal of empty operations.

Classic equality-key arrays are validated before materialization, using shared
values and their logical BSON sizes. Planner serialization errors now report
the exact size, hexadecimal size, maximum and first element without materializing
BSON copies of shared values. The 15/16 MiB cases pass all four captured forms.
Eligible basic joins accept the captured repeated-value arrays of 17 through
80 MiB; classic and explicit-pipeline
forms reject those arrays with code 10334, and expression forms report their
serialized expression size. Both initial batches and getMore error timing are
compared against MongoDB 8.0.38.

All 98 new comparisons pass, resolving 36 key-resource differences and 24
stage-eligibility differences in the preceding binary. Captures retain full
request/reply BSON and compare documents in order, cursor namespace/liveness
and decoded errors. The failed baselines and their source/binary bindings are
retained. Validation passes 41,011 targeted Python checks, 326 distinct native
tests, formatting, strict Clippy/build and 69 Node scenarios. The 480-check
focused run and three repeated native checks are excluded from distinct totals.
See `tests/mongodb/lookup_local_key_provenance.json`.

This adds key-construction eligibility and diagnostics. Basic hash/index/nested
loop execution, collection/index dependencies, query-prefix buffering and
actual lookup/unwind coalescing remain incomplete. Eligible basic keys still
materialize for query matching, and exact threshold/depth/buffer/resource
boundaries and broader optimizer interactions require further coverage.

Separate unregistered baselines against the preceding committed binary retain
117 differences across 336 foreign collection/index mutation cases and eight
differences across 30 missing-foreign cases. They establish the next dependency
and join-execution work; they are excluded from this candidate's passing totals.
Dropped-collection UUIDs are checked against each endpoint's collection metadata
before normalizing that UUID alone. Raw captures and baseline binaries remain
bound to their source commits.

The registered full-suite expectation is 1,250,926 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Older frozen runs
remain attributed to their own commits. Inventory counts remain 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Missing foreign collections at lookup cursor creation

Eligible basic lookups now resolve whether their foreign collection exists
while the aggregation cursor is prepared, including an initial batch size of
zero. A foreign source absent at that point stays empty for that cursor after
a later collection or index creation. This state is retained across outer rows
and batches. Classic prefixes and explicit foreign pipelines keep their
existing collection-resolution behavior. Interrupt checks still precede each
lookup, including the empty-source result.

All 30 new comparisons pass against MongoDB 8.0.38. They cover basic joins with
default and disabled disk use, classic prefixes, explicit empty pipelines and
uncorrelated pipelines, with later collection creation, indexed creation or no
mutation, and initial batch sizes zero and one. They resolve the eight retained
differences captured against commit b6a8941bfde3f30ddaf34c1d981f1ec92a986443.
Full request/reply BSON, returned document order, cursor namespace/liveness and
decoded errors are preserved and compared without normalization.

Validation passes all 4,239 targeted lookup/protocol comparisons, 326 distinct
native tests, formatting, strict Clippy/build and 69 Node scenarios. The
510-check focused run and three repeated native checks are excluded from
distinct totals. The broader 41,011-check regression pass belongs to the
preceding local-key commit, not this binary. See
`tests/mongodb/lookup_missing_provenance.json`.

Existing foreign collections still need native join strategies, collection/index
dependencies and query-prefix buffering. The earlier 336-case mutation baseline
retains 117 recorded differences and remains unregistered; this checkpoint does
not claim those cases pass. Multiple joins, nested scopes and remaining optimizer,
resource, collation, view and distributed behavior need further auditing.

The registered full-suite expectation is 1,250,956 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Older frozen runs
remain attributed to their own commits. Inventory counts remain 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Lookup query prefixes and outer collection lifetime

The first eligible basic lookup now runs in a separate query prefix. A terminal
prefix requests outer rows individually, so later updates and deletes affect
unconsumed rows. Residual stages consume buffered joined results instead, using
the existing initial 32-row queue and four-MiB source budget. Source UUIDs are
captured during preparation. A native prefix retains its outer collection
dependency through group output and until prefix EOF, even after the raw scan
has finished. A parent can release an exhausted prefix while keeping buffered
results. Group opening validation preserves stage order across the split.

The 300 new comparisons cover ten pipeline shapes, indexed and unindexed foreign
collections, five outer mutations and initial batches of zero, one and three.
They compare complete returned BSON, cursor namespace/liveness and decoded
errors. Collection-drop UUIDs are checked against each endpoint's captured
metadata before normalizing that UUID alone. The reference captures distinguish
bare native restore errors from errors wrapped while a residual pipeline pulls
the prefix. All 144 differences in the preceding committed binary are resolved.

The first candidate retained eight cursor-exhaustion differences for limits
after lookup, including six previously passing labels. The corrected candidate
keeps those cursors open after their last limited row until the next getMore
observes EOF. Failed source snapshots, binaries and request/reply captures are
retained. Validation passes 41,341 targeted Python checks, 326 distinct native
tests, formatting, strict Clippy/build and 69 Node scenarios. The 810-check
focused run and three repeated native checks are excluded from distinct totals.
See `tests/mongodb/lookup_outer_provenance.json`.

A separate unregistered 336-case foreign-mutation matrix now has 105
differences, down from 117: buffering joined output resolves twelve project-after
cases. This group is excluded from passing totals. Foreign hash/index/nested-loop
strategies and foreign collection/index dependencies remain incomplete. Broader
prefix extraction, multiple joins, outer selected-index retention after scan EOF,
point/group/limit interactions and resource boundaries need further auditing.

The registered full-suite expectation is 1,251,256 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Older frozen runs
remain attributed to their own commits. Inventory counts remain 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Foreign lookup snapshots and cursor dependencies

Eligible basic lookups now choose a retained foreign snapshot, a selected ordered
index, the identifier index, or a collection scan during cursor preparation.
Visible ready nonsparse leading-field indexes take precedence; shorter key
patterns and then BSON key-pattern order resolve competing supported indexes.
Without an index, disk use permits a snapshot for at most 10,000 documents and
100 MiB of BSON data. The preparation scan reads sizes without retaining rows.
Execution captures the snapshot on its first pull, so foreign mutations after
an empty opening batch remain visible. Indexed and ordinary scans reread rows.
Snapshot matching currently uses the ordinary matcher, without a hash table.

Foreign collection UUIDs and selected index incarnations remain dependencies
until the native query prefix reaches EOF. Terminal restore errors are bare;
errors from a prefix feeding residual stages receive the enclosing command's
executor context. Exhausting a prefix releases its dependencies while its parent
can retain buffered joined output. Missing foreign collections stay empty.

The 756 new comparisons cover foreign mutations, retained snapshots, disabled
disk use, selected and unused indexes, competing index patterns and cursor
batch boundaries. They resolve 227 differences recorded against the binary
later committed as 0e683aeb2. Returned BSON, cursor liveness and errors are compared;
foreign UUIDs are validated against endpoint metadata before UUID normalization.
Validation passes 42,097 targeted Python checks, 326 distinct native tests,
formatting, strict Clippy/build and 69 Node scenarios. The repeated 1,566 focused
checks and three repeated native tests are excluded from distinct totals.
See `tests/mongodb/lookup_foreign_provenance.json`.

A separate 36-case resource followup retains 16 differences and is excluded from
passing totals. A further 48 output-boundary comparisons retain 32 differences;
five reference-only lifecycle probes distinguish retained native wire-error
cursors from cursors closed by classic BSON or native array errors. These are
also excluded from passing totals. Native array accounting and diagnostics, final BSON/message
limits, lookup/unwind coalescing and classic string diagnostics remain open.
Shared local-key matching, hash-table execution, spilling, the physical storage
threshold, broader multikey/index-order/deadline audits, multiple joins and
outer selected-index retention after scan EOF also remain incomplete.

The registered full-suite expectation is 1,252,012 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Inventory counts
remain 39 partial and 121 pending commands, 16 partial and 31 pending aggregation
stages. Completion and inventory audit remain false.


## Lookup resource accounting and output limits

Native scan and indexed lookup arrays now account for each foreign BSON object
and its nine-byte value slot, rejecting an addition at the 100 MiB boundary with
code 146. Retained snapshots assemble their arrays without that intermediate
cap. Classic lookup uses document allocation size and checks the previous total
after pulling the next result, allowing a final overshoot at EOF. Classic string
allocation errors now include the requested size and limit.

Classic aggregation output validates the BSON object before returning a row.
Terminal native lookup output reaches the wire message limit after advancing
the cursor. That late wire error retains the cursor; classic BSON and native
array errors close it. Exact-size tests cover both opening and continuation
batches, repeated oversized rows, and the following EOF or missing-cursor reply.

The 152 new comparisons resolve 64 differences retained against f137c8075.
Validation passes 42,538 targeted Python checks, 326 distinct native tests,
formatting, strict Clippy/build and 69 Node scenarios. The 1,718 repeated focused
checks and three repeated native tests are excluded from distinct totals.
Raw BSON replies, including large successful frames in compressed archives,
are retained and verified. See `tests/mongodb/lookup_limits_provenance.json`.

Lookup/unwind coalescing remains incomplete. Four earlier large-join differences
remain open; a separate 128-case streaming probe retains 52 differences against
this binary, covering foreign error timing and early limits. These failures are
excluded from passing totals. A further 120-case buffered-cursor probe retains
21 differences; 432 shape controls pass but are not registered or counted here.
Hash-table execution, shared local-key traversal,
spilling, the physical storage threshold, broader multikey/index/deadline audits,
multiple joins and outer selected-index retention after scan EOF remain open.

The registered full-suite expectation is 1,252,164 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Inventory counts
remain 39 partial and 121 pending commands, 16 partial and 31 pending aggregation
stages. Completion and inventory audit remain false.


## Streaming lookup/unwind and retained foreign read views

Adjacent lookup/unwind stages now emit joined rows with one foreign result of
lookahead. A later foreign error therefore occurs before the current output,
while an early limit can dispose of the remaining foreign execution. Empty
preservation, nested output fields and array-index writes use ordinary unwind
field ordering. Streaming does not construct or cap a complete joined array.
Eager joins share foreign construction, cache accounting and EOF handling.

Foreign source queries retain their ordinary source buffers. Coalesced local/
foreign joins select supported ordered indexes before preparing the foreign
pipeline, retaining the selected index until its source reaches EOF. Foreign
data keeps its read view across client batches; current catalog checks still
detect collection or selected-index drops at source restoration. Later outer
rows see later data. The underlying ReadSnapshot can move between workers,
selects only read-only point/stream APIs, and rejects incompatible histories.
Ordinary transactional/catalog reads keep the command's begin view. Identifier
point and large-key bucket reads honor the selected data view. Three new storage
tests cover retention, restoration, invalid use and checkpoint replacement.

The 688 new comparisons resolve 77 differences retained against 85620a108.
Validation passes 43,226 targeted Python checks, 352 distinct native tests,
formatting, strict Clippy/build and 69 Node scenarios. The 702 repeated focused
checks and six repeated native tests are excluded from distinct totals. Native
coverage now includes the complete default sto-rocksdb suite. Failed compile v1
and runtime v2 attempts remain in the evidence archive; v2 retained 25 differences.
See `tests/mongodb/lookup_unwind_provenance.json`.

Post-unwind match absorption remains incomplete: a separate 360-case probe
retains 48 differences against this binary and is excluded from passing totals.
An expanded 1,872-case filter probe retains another 284 differences, including
72 unsupported constant-false predicate cases. These probes are not registered
or included in passing totals. The older full-suite run on 6591954 closed with
a TTL definition failure after 684 passing groups. A separate current-binary
reproduction finds the same 108 extra error-context prefixes in 220 TTL cases;
that failed group is also excluded from passing totals.
Broader optimizer, nested source lifetime, resource/deadline and alternate
query-framework audits remain open. Hash-table joins, shared local-key matching,
spilling, the physical storage threshold, broader index planning, multiple native
joins and outer selected-index retention after raw EOF also remain incomplete.

The registered full-suite expectation is 1,252,852 Python checks including 24
safety checks and 69 Node scenarios, not a full-suite pass. Inventory counts
remain 39 partial and 121 pending commands, 16 partial and 31 pending aggregation
stages. Completion and inventory audit remain false.


## TTL definition error context

Index creation now attaches specification context only to early index-definition
validation. TTL duration and compound-index checks retain their own complete
diagnostics. Catalog normalization shares the same validation and keeps its
existing field order. The native TTL fixtures exercise command normalization.

This fixes all 108 error-message differences in the existing 220 TTL definition
cases. They were reproduced against the preceding checkpoint after the older
6591954 full-suite run stopped in that group after 684 passing groups. Validation
passes 2,572 targeted Python checks across TTL definitions, conflicts, expiration,
catalogs, index creation and index drops; 352 distinct native tests; formatting,
strict Clippy/build; and 69 Node scenarios. Two repeated native fixture tests are
excluded from the distinct total. See `tests/mongodb/ttl_context_provenance.json`.

No new Python cases are registered. The full expectation remains 1,252,852 Python
checks including 24 safety checks and 69 Node scenarios, not a full-suite pass.
The separate lookup-filter and constant-predicate probes remain failing and
excluded from passing totals. Inventory counts remain 39 partial and 121 pending
commands, 16 partial and 31 pending aggregation stages; completion and inventory
audit remain false.


## Lookup filter absorption and constant query predicates

Coalesced lookup/unwind can now absorb supported predicates on joined subfields.
Nested and numeric path suffixes descend into the foreign matcher. Whole-output
comparisons, computed expressions and element matches remain downstream, as do
filters when unwind preserves empty results or writes array indexes. Independent
outer clauses still move before the join. Absorbed matchers remain parsed through
foreign pipeline construction and cache placement, retaining field dependencies
that planner serialization can erase, including empty membership predicates.

The query parser accepts `$alwaysFalse` and `$alwaysTrue` with numeric integral
value one and preserves operand diagnostics across find, aggregate, count and
distinct. Constant-false predicates retain their stage position; independent
clauses can still move. Sort now uses the same matcher splitting rules instead of
moving an entire following filter ahead of observable sort errors.

The 2,696 new comparisons resolve 652 differences retained against 8ae0927a9 and
96 against 4f6b1cfe3. Validation passes 45,922 targeted Python checks, 352 native
tests, formatting, strict Clippy/build and 69 Node scenarios. The 2,710 focused
checks are repeated in the broader run and excluded from its distinct total.
The failed first candidate retained 36 behavioral differences and 32 cursor
envelope-order comparisons. An audited comparator correction permits only
command/cursor envelope field order while retaining BSON types and result-document
field order. The second candidate's missing test call-site argument failed to
compile; its inputs and log are retained. See `tests/mongodb/lookup_match_provenance.json`.

Broader optimizer, nested source lifetime, collation, resource/deadline, alternate
query-framework and constant-predicate context audits remain open. The registered
full expectation is 1,255,548 Python checks including 24 safety checks and 69 Node
scenarios, not a full-suite pass. The full run from 4f6b1cfe3 has separate frozen
inputs and does not validate these new changes. Inventory remains 39 partial and
121 pending commands, 16 partial and 31 pending aggregation stages. Completion
and inventory audit remain false.


## Sort-by-count and outer document sources

`$sortByCount` now parses its operand and expands to the existing group and
count-sort executors. Binding observations follow both expanded stages so
correlated lookup prefix caches remain aligned. Input and expanded pipeline
limits retain their distinct reference error replies.

Top-level `$documents` now supplies collectionless aggregation. Its expression,
array check, unwind and document validation use the shared value pipeline.
An empty initial batch defers source evaluation. Expression parsing precedes
namespace and placement checks; optimization errors precede cursor execution.
Document cursors retain the pending input and use ordinary cursor response
budgets and storage access for following lookup stages.

Foreign groups select classic expression execution, including correlated and
keyed lookup pipelines. Empty field-path components retain the reference hint;
negative square-root and native addition type errors retain their full messages.

Validation passes 986 new comparisons, 21,736 targeted Python checks, 352 native
tests, formatting, strict Clippy/build and 69 Node scenarios. The 1,000 focused
checks repeat in the broader run and are excluded from its distinct total.
The initial 842 cases retained 842 differences against 4f6b1cfe3. The first
candidate passed native checks but retained 51 comparison differences. Two
additional 72-case probes retained 76 differences against that candidate and
now pass. A supplemental 96-case document cursor-lifetime probe also passes;
it remains outside registered expectations and the targeted count above.
All failed inputs, binaries and captures remain available through
`tests/mongodb/sort_by_count_provenance.json`.

Full source-option, lifecycle, raw BSON, resource/deadline, optimizer, collation
and distributed audits remain open. Registered expectations are 1,256,534 Python
checks including 24 safety checks and 69 Node scenarios, not a full-suite pass.
The active full run from 4f6b1cfe3 has independent frozen inputs and does not
validate these changes. Inventory remains 39 partial and 121 pending commands;
17 aggregation stages are partial and 30 pending. Completion and inventory
audit remain false.


## Bucket aggregation and foreign scan trials

`$bucket` validates constant boundaries and defaults, then expands to the shared
group and ascending-sort executors. It preserves missing values, numeric type
comparisons, lower-bound labels, output accumulators, option validation order
and cursor error timing. Lookup cache stages count toward expanded limits.
Shared switch execution retains native/classic error codes and constant-branch
optimization errors. Group-field and expression-object diagnostics retain the
captured field names and BSON text.

Foreign unindexed, unsorted collection sources perform a planning trial even
with one solution. Trial rows and EOF are retained separately from cursor source batches, so
collection identity survives until the cursor consumes them. Later scan reads
observe the resumed command view without evaluating projection twice. Fresh trials use the 101-result and scan-work limits. Query
shapes with predicates use the existing collection-local cache and invalidation;
empty queries trial without caching. Cached plans also buffer the initial result
window. Exhausted sources skip planning when a prefix cache replays. Existing indexed, sorted and nested
planner paths remain unchanged and require further auditing. Cached-plan work
growth and replanning also remain open.

Validation passes 1,742 newly registered comparisons, 23,478 targeted Python
checks, 352 native tests, formatting, strict Clippy/build and 69 Node scenarios.
The 2,116 focused checks repeat in the broader total. The first candidate passed
native checks but retained 32 focused differences; a separate typed-boundary
probe retained another 32 against that binary. The second candidate passed focused and Node checks but retained 109 differences
in three broader lookup groups. Two further cursor probes retained 15 differences
against that candidate. The 1,111 retained baseline differences span the parent
binary and two failed candidates. The previously
supplemental 96 document-cursor lifetime comparisons are now registered.
Inputs, binaries and captures are recorded in `tests/mongodb/bucket_provenance.json`.

A supplemental 60-case numeric-ID scan-work probe retained 12 differences
against the second candidate. A 257-document diagnostic confirms differing
physical scan orders, so numeric insertion positions did not identify the same
trial-work positions. One repeated case with fixed-width string IDs and explicit
scan-order assertions passes on this binary. Its comparator is unchanged. These
unregistered probes are excluded from all totals above; the full ordered-fixture
matrix remains open. See the retained fixture audit in the provenance record.

Full BSON, expression, accumulator, collation, optimizer, resource, cancellation,
source lifecycle and distributed audits remain open. Registered expectations
are 1,258,276 Python checks including 24 safety checks and 69 Node scenarios,
not a full-suite pass. The active full run from 4f6b1cfe3 has independent frozen
inputs and does not validate this change. Inventory remains 39 partial and 121
pending commands; 18 aggregation stages are partial and 29 pending. Completion
and inventory audit remain false.


## Facet branches and shared stage diagnostics

`$facet` executes independent branch pipelines over shared input batches. Each
branch retains its execution state across pauses. The last consumer to request
the next batch resumes first, and branches that finish stop consuming input.
Results preserve branch field order and include empty arrays for empty input.
The shared input buffer and constructed result each use a 100 MiB boundary;
`allowDiskUse` does not bypass the facet result limit. Ordinary cursor output
limits still apply. Branch dependencies and lookup variable reads participate
in the existing planning and cache machinery.

Parsing validates branch names and envelopes before constructing the pipelines,
then checks expanded stage limits and placement. Valid ordinary forms of stages
that cannot execute within a facet produce placement errors. Their complete
standalone operand and namespace validators remain unfinished. Shared skip and
limit validation now preserves observed BSON-specific diagnostics. Replacement
stages retain the alias, resulting BSON value and input document in errors.

Validation passes 1,806 newly registered comparisons, 25,284 targeted Python
checks, 352 native tests, formatting, strict Clippy/build and 70 Node scenarios.
The 2,470 focused checks repeat in the broader total. The 1,718 retained baseline
differences span verified commit e3d578 and the second facet candidate. Native
attempt one failed Clippy after passing its tests. Candidate two retained ten
focused differences; candidate three retained 160. All attempts and source
bindings remain in `tests/mongodb/facet_provenance.json`.

The initial three-branch probe used pending `$ln`, so its 72 parse-time failures
could not measure scheduling. A revised probe uses supported `$mod` arithmetic
for the third distinct runtime error. Its cursor capture and comparator are
unchanged. Original probes and failures are retained separately; `$ln` remains
pending and is not covered by the passing scheduling claim.

The corrected ordered-fixture lookup scan-work matrix has also closed with
60 comparisons and no differences on parent commit 10ce05fa9. Every case asserts
the same physical scan order on both servers. Its comparator is unchanged and
the earlier numeric-fixture failures are retained. This is supplemental evidence
on the parent binary, excluded from all registered and facet passing totals.

Another 36 supplemental comparisons on this facet binary pass grouped and
sorted branch state across input batches, early branch disposal, and consecutive
top-level facets. Their source and captures are retained separately and are
excluded from the registered totals above.

Full raw-BSON validation, forbidden-stage operand validation, optimizer and
collation behavior, cancellation, resource accounting, cursor/catalog lifetime,
indexed sources and distributed execution still require audits. Registered
expectations are 1,260,082 Python checks including 24 safety checks and 70 Node
scenarios, not a full-suite pass. The independent full run from 4f6b1cfe3 does not
validate this change. Inventory remains 39 partial and 121 pending commands;
19 aggregation stages are partial and 28 pending. Completion and inventory audit
remain false.


## Natural, common and arbitrary-base logarithms

`$ln`, `$log10` and `$log` now execute with MongoDB 8.0 numeric conversion,
null propagation, argument evaluation order and observed errors. `$log` selects
classic group execution. Native unary logarithms preserve double NaN bits and
produce a missing execution value for signaling Decimal128 NaNs. Nested
`$subtract` and unary group accumulator errors now retain their full diagnostics.

Decimal operations use the permissively licensed Intel Decimal Floating-Point
Math Library 2.0 Update 1, pinned to the bytes shipped with r8.0.38. The new
`mako-mongodb-decimal` crate contains a fixed-width C bridge; expression logic
stays in Rust. Local rounding/status arguments avoid shared mutable arithmetic
state. Builds verify all 321 upstream source files and retain their license and
line endings. The existing toolchain resolves dependencies offline. Validation
covers the current Linux 64-bit little-endian build; other platforms are unaudited.

Validation passes 28,964 newly registered comparisons, 105,516 targeted Python
checks, 353 native tests, formatting, strict Clippy/build and 71 Node scenarios.
The 28,978 focused checks repeat in the broader total. Initial numeric matrices,
raw decimal and NaN encodings, mixed bases, optimizer/read contexts and pipeline
writes retain exact BSON results and complete errors. The original 72-case facet
rotation probe now executes with logarithms and passes. Its registration changes
only the public function name to avoid colliding with the modulo variant.

The first candidate retained eight nested subtraction message differences,
96 precision differences and 192 signaling-composition differences. The second
native attempt failed to compile a diagnostic string argument. These attempts,
source snapshots and raw captures remain in `tests/mongodb/logarithm_provenance.json`.
A separately audited update comparator correction permits command-envelope
field order through the suite's existing normalizer. It preserves BSON types,
write errors and stored document bytes. All 192 corrected cases pass, while the
pre-logarithm baseline still differs in all 192. No captures were rewritten.

The complete registered expectation is 1,289,046 Python checks including 24
safety checks and 71 Node scenarios. This is not a full-suite pass. The older
full run from 4f6b1cfe3 is independent of this change. Commands remain 39 partial
and 121 pending; stages remain 19 partial and 28 pending. Expressions now include
111 partial entries. Complete raw-BSON, optimizer, collation, resource/lifecycle,
platform and distributed execution audits remain open. Completion and inventory
audit remain false.


## Exponential and power expressions

`$exp` and `$pow` now execute with observed MongoDB 8.0 numeric promotion,
integer widths, overflow fallback, null propagation and complete errors.
Power operands evaluate before null propagation in both executors. Integer
powers retain int32 or int64 where representable and fall back to double on
overflow. Decimal powers preserve signaling NaNs until calculation, use the
pinned library's specialized base-two and base-ten operations, and retain the
reference's final decimal coefficient and exponent.

Validation passes 35,454 newly registered comparisons, 140,970 targeted Python
checks, 354 native tests, formatting, strict Clippy/build and 72 Node scenarios.
The 31,628 focused checks repeat in the 137,130-check broader run. An additional
3,840 competing-operand cases passed on that same binary, were registered,
and passed through their public test entry point. Their supplemental run
repeats 14 protocol checks, which are excluded from the distinct total. Only
one test import, one invocation and its unchanged probe file were added
after the broad validation. Earlier test bodies and every native input remain
identical. Comparisons cover raw
BSON outputs, integer boundaries, non-finite payloads, optimizer/read contexts,
cursor batches and pipeline writes. All new cases differ against the retained
pre-exponential binary. The first candidate's 12 null/evaluation differences
and 192 signaling-NaN differences remain captured in
`tests/mongodb/exponential_provenance.json`.

An initial Node assertion expected native-group errors after an identifier
shortcut. MongoDB itself returned the classic error there. The corrected test
asserts that exact error and separately checks the native-group error. Both
failed runs and the corrected scenario remain recorded. The full integration
runner now discovers every driver file. Its former explicit list omitted the
facet and logarithm files that had passed in the standalone driver suite.
The report now also counts the already-executed count driver, which its
previous summary omitted. Three initial final-validation launches stopped on
a Python function-name import error before starting any comparisons. Their
frozen source and reproduced tracebacks remain recorded; registration was
corrected before the successful validation runs.

The registered full expectation is 1,324,500 Python checks including 24 safety
checks and 72 Node scenarios. This is not a full-suite pass. The independent
full run from 4f6b1cfe3 retains its own frozen source. Commands remain 39 partial
and 121 pending; stages remain 19 partial and 28 pending. Expressions now have
113 partial and 40 pending entries. Full raw-BSON, optimizer, collation,
resource/lifecycle, platform and distributed audits remain open. Completion
and inventory audit remain false.


## Trigonometric and angle expressions

The twelve unary trigonometric/hyperbolic expressions, `$atan2`,
`$degreesToRadians` and `$radiansToDegrees` now execute with the observed
MongoDB 8.0 numeric promotion, domain validation, null propagation and errors.
Seven bounded functions preserve raw NaN input bytes, including signaling
payloads. Other functions calculate through the existing pinned decimal
library or floating-point operations. Decimal angle conversions retain the
reference's rounded factor and final coefficient/exponent. `$atan2` validates
its left operand immediately in classic execution; native groups retain their
observed evaluation and null-folding order.

Validation passes 101,364 newly registered comparisons, 256,424 distinct
targeted Python checks, 355 native tests, formatting, strict Clippy/build and
73 Node scenarios. The focused run has 101,378 checks including 14 protocol
checks. The 155,060-check regression run covers the previous arithmetic,
logarithm, power, aggregation, facet and string behavior on the same binary; the
repeated 14 protocol checks are excluded from the distinct total. Exact BSON
comparisons cover decimal cohorts, floating-point bits, non-finite payloads,
parser and competing-operand errors, read/group contexts, cursor batches and
pipeline writes. All new cases differ against retained pre-trigonometric
binaries. A 194-row native fixture and 1,812-output standalone decimal prototype
also match captured reference bytes.

The first candidate retained 36 differences in null folding. A supplemental
9,216-case nesting matrix found another 396 folding differences and 12 classic
`$concat` diagnostic differences. Native `$atan2` now recognizes a known-null
first operand, or a known-null second operand after a constant first operand,
and exposes that result to parent expressions. Classic `$concat` diagnostics
now include the BSON operand type. All failed captures remain recorded, and
14,090 existing string regression checks pass on the corrected binary.

After focused and regression validation, only the nine test registrations and the already
validated Node scenario were added to the suite. All native inputs and
focused test bodies remained identical. Their source hashes, reference
captures, baseline failures and final runs are recorded in
`tests/mongodb/trigonometric_provenance.json`.

The registered full expectation is 1,425,864 Python checks including 24 safety
checks and 73 Node scenarios. This is not a full-suite pass. The independent
full run from 4f6b1cfe3 retains its own frozen source. Commands remain 39 partial
and 121 pending; stages remain 19 partial and 28 pending. Expressions now have
128 partial and 25 pending entries. Full raw-BSON, optimizer, collation,
resource/lifecycle, platform and distributed audits remain open. Completion
and inventory audit remain false.


## Date extraction and timezones

Thirteen scalar date extractors and `$dateToParts` now accept BSON dates,
Timestamps and ObjectIds, with named timezones, numeric offsets and ISO week
fields. The calendar crate uses the separately MIT-licensed timelib 2026.02
sources pinned from the MongoDB 8.0.38 tree. Its build verifies all 36 upstream
file digests. A small original C bridge owns per-call calendar objects; the
server handles BSON conversion, option syntax, validation and execution order.
The existing date conversion parser is unchanged.

Validation passes 63,146 newly registered comparisons, 412,715 distinct
targeted Python checks, 357 native tests, formatting, strict Clippy/build and
74 Node scenarios. The focused run includes 14 protocol checks, for 63,160
checks in total. The 349,569-check regression run covers prior arithmetic,
trigonometric, string, conversion, planner, iteration, aggregation and facet
behavior on the same binary. The repeated 14 protocol checks are excluded
from the distinct total. The original regression runner retained exit 1:
it omitted the conversion fixture and replaced a real query helper while
instrumenting nine iteration groups. Those ten groups passed two separate
replays on the same source and binary. Their 28 repeated protocol checks are
also excluded. The reconciled result retains all original reports and verifies
the source archives and the added fixture digest.
All seven new matrices differ against the retained
pre-date binary. The calendar fixture contains 255 independent reference rows;
standalone extraction checks cover 270 UTC and 1,632 timezone outputs.

Captured cases cover the complete signed millisecond range, historical offsets,
leap dates, DST transitions, null and missing arguments, unsigned Timestamp
seconds and signed ObjectId seconds. `$isoWeekYear` retains the observed BSON
int64 result in classic execution and int32 in native groups. `$dateToParts`
fields use int32. Scalar extraction and `$dateToParts` preserve their different
validation and null-handling order. Native scalar extraction also retains the
observed treatment of dynamic empty and invalid timezone identifiers.

The first candidate retained 600 differences across three captures. These
identified 240 timezone diagnostic differences, 168 native timezone lookup
differences, 104 existing `$divide` diagnostic differences, and 88 native
`$dateToParts` folding differences. The corrected implementation preserves
compact value diagnostics and removes unused date bindings when a known
null timezone or a fixed ISO validation result determines the native result.
All failed attempts and the subsequent source verification remain recorded.

An additional 2,688-case multiple-error audit found 180 argument-count
message differences in the unchanged shared `$size` parser. A separate
600-case probe found 240 such differences across `$arrayElemAt`, `$in`,
`$first`, `$last` and `$size`. Those failures remain an explicit next step and
are excluded from the passing totals above. Their captures and the unchanged
parser source digest are retained in the provenance and compatibility inventory.

After focused and regression validation, only seven test registrations and
the validated Node scenario were added. Native inputs and test bodies remained
identical. `tests/mongodb/date_parts_provenance.json` records source hashes,
reference captures, baseline failures, calendar source identity and final runs.

The registered full expectation is 1,489,010 Python checks including 24 safety
checks and 74 Node scenarios. This is not a full-suite pass for this commit.
The older full run from 4f6b1cfe3 completed all 755 Python groups: 1,252,852
checks including 24 safety checks, plus 69 Node scenarios. Its original
verifier exited 1 on a stale session-cache expectation (10,228 versus the
recorded 10,937); its Node report also omitted the executed count-driver
scenario. A separate audit verified all 1,932 frozen inputs, source archive,
completed groups and each Node success message. The original failed verifier
and frozen report are preserved. This older result does not cover later
commits. Commands remain 39 partial
and 121 pending; stages remain 19 partial and 28 pending. Expressions have
142 partial and 11 pending entries. Full raw-BSON, optimizer, collation,
resource/lifecycle, platform and distributed audits remain open. Completion
and inventory audit remain false.


## Shared array argument-count diagnostics

`$arrayElemAt`, `$in`, `$first`, `$last` and `$size` now report the operator
name and expected/supplied argument counts. This resolves the explicit parser
follow-up recorded in `tests/mongodb/date_parts_provenance.json`. Child parsing
still precedes argument-count validation; error code 16020 and evaluation
behavior are unchanged.

The retained parent failed 240 of 600 array-arity cases and 180 of 2,688
date-parser ordering cases. Both matrices now pass. Validation totals
44,279 targeted Python checks, 357 native tests, formatting, strict
Clippy/build and 74 Node scenarios. The Python run also covers existing array,
date-parser, planner and aggregation error paths. Only the two Python
registrations were added after validation; native inputs and test bodies
remained identical. `tests/mongodb/array_arity_provenance.json` binds these
results to the source, binary, reference server and retained failures.

The registered full expectation is 1,492,298 Python checks including 24 safety
checks and 74 Node scenarios; this is not a full-suite pass for this commit.
Commands remain 39 partial and 121 pending, stages 19 partial and 28 pending,
and expressions 142 partial and 11 pending. Completion and inventory audit
remain false.


## Date construction

`$dateFromParts` now constructs BSON dates from calendar or ISO week fields.
It supports named timezones, numeric offsets, DST transitions and fields that
carry into adjacent units. The calendar bridge validates bounds before calling
the pinned timelib implementation. It checks whole-second conversion for
overflow and uses defined unsigned arithmetic for the observed fractional
wrap at the signed timestamp limit.

Validation passes 27,472 newly registered comparisons, 144,415 distinct
targeted Python checks, 359 native tests, formatting, strict Clippy/build and
75 Node scenarios. A separate regression covers the existing date extractors,
array diagnostics, conversion fixtures, planner and iteration behavior. The
repeated 14 protocol checks are excluded from the distinct total. All nine new
matrices differ against the retained pre-construction baseline. The calendar
fixture contains 1,070 distinct inputs decoded directly from reference BSON;
the external kernel checks cover 1,264 comparisons and 26 null bypasses.

The implementation preserves the observed differences between classic and
native validation. Classic execution checks time fields and timezone before
calendar fields. Native execution converts fields in calendar order, checks
the timezone type, then applies null and range checks. Captured cases also
cover child parsing order, constant timezone validation, elimination of unused
bindings, empty sources, write failures and cursor continuation. The first
external kernel attempts exposed overly strict second bounds and the separate
whole-second overflow check; those failed captures remain in the provenance.

Only the nine Python registrations and the validated Node driver were added
after validation. Native inputs and test bodies remained identical.
`tests/mongodb/date_from_parts_provenance.json` records the source bindings,
reference captures, retained failures and remaining audits.

The registered full expectation is 1,519,770 Python checks including 24 safety
checks and 75 Node scenarios. This is not a full-suite pass for this commit.
The independent full run from 1174afaa4 retains its earlier frozen source.
Commands remain 39 partial and 121 pending; stages remain 19 partial and
28 pending. Expressions have 143 partial and 10 pending entries. Completion
and inventory audit remain false.

The independent full run on 1174afaa4 stopped after 100 passing groups at distinct_commands: three invalid a..b paths include a duplicated field-path hint. The frozen 2402 inputs were verified; the original failure and audit are retained. This failure was subsequently repaired in the distinct diagnostic checkpoint below. The date-construction targeted validation remains passing.


## Distinct field-path diagnostics

The distinct command now uses the diagnostic supplied by the shared field-path
validator directly. Invalid paths such as `a..b` produce one field-path hint.
The wrapper previously added the same hint a second time.

Distinct path diagnostics pass 31682 targeted Python checks, 359 native tests and 75 Node scenarios. The three doubled-hint replies retained from the 1174afaa4 full run and 162e9cb08 baseline now match MongoDB. No new test cases were registered. Full expectation remains 1519770 including 24 safety checks and 75 Node scenarios, not a full-suite pass.

`tests/mongodb/distinct_path_provenance.json` preserves both failing runs,
their frozen inputs and the passing repair. Completion and inventory audit
remain false.


## Date-string parsing

`$dateFromString` supports default parsing, explicit formats, timezone arguments,
and lazy `onError` and `onNull` expressions. It preserves byte-oriented parse
errors, including invalid UTF-8 and embedded NULs. The calendar adapter owns its
input terminator and parse result; diagnostic bytes remain valid after that
result is freed. Seconds conversion and microsecond addition have separate
overflow checks, and duration errors remain outside the conversion fallback.

Validation passes 48,140 newly registered comparisons, 219,389 distinct targeted
Python checks, 362 native tests, formatting, strict Clippy/build and 76 Node
scenarios. Existing date extraction/construction, conversion, array diagnostics,
distinct, planner and iteration cases form the broader regression. The repeated
28 protocol checks are excluded from the distinct total. Group/BSON execution,
cursors and memory checks add 7,949 distinct regression comparisons. The original nine matrices differ in every case against the retained
pre-implementation baseline. The additional 576 symbol-boundary cases expose
444 baseline mismatches, including 60 shared pipeline mismatches without a
date-string expression. The native fixture contains
591 distinct reference inputs: 390 dates, 198 conversion-overflow cases and
three addition-overflow cases. All 875 external kernel comparisons also pass
with non-NUL guard bytes immediately after the declared input length.

Captures cover child parsing order, constant option validation, null inputs,
empty collections, discarded bindings, raw BSON and legacy types, writes,
queries and cursor continuation. Classic and native validation retain their
observed ordering and diagnostic differences. The first native attempt exposed
the parser's terminating-byte requirement; the failed source and fixture output
remain preserved alongside the guarded repair. Other retained failures include
three initial arithmetic mismatches and a non-UTF8 reference capture error.
The second candidate retained 174 mismatches in grouped option evaluation and
legacy-symbol output. The revision preserves eager accumulator bindings while
allowing group-key inlining. Native terminal groups retain symbol tags; crossing
into a following classic pipeline converts them to strings, including nested
container values. The dedicated symbol matrix checks both boundaries. Four
further mismatches in the third candidate showed that a constant string input
and known-null timezone discard the unused format binding in accumulator
inputs as well. The final candidate preserves that simplification.

Only Python registration and the already validated Node driver were added after
runtime validation. Native inputs and test bodies remained identical.
`tests/mongodb/date_from_string_provenance.json` records these bindings and
remaining audits. The registered full expectation is 1,567,910 Python checks
including 24 safety checks and 76 Node scenarios. This is not a full-suite pass.
The independent run from bf8344ce4 passed 1,519,770 Python checks including
24 safety checks and 75 Node scenarios. Its 2,417 frozen inputs and 167 diagnostic
files were verified after resuming work. That run predates this change.
Commands remain 39 partial and 121 pending; stages remain 19 partial and
28 pending. Expressions have 144 partial and nine pending entries. Completion
and inventory audit remain false.


## Date formatting

`$dateToString` formats dates, timestamps and ObjectIds with explicit formats,
timezones and `onNull`. It preserves literal bytes, month names, ISO week fields,
historical offsets and executor-specific validation. Native group expressions
with a dynamic timezone retain the default `Z` suffix. Classic formatting reports
out-of-range components; native formatting yields missing after fallback
validation succeeds. An empty dynamic timezone works as UTC when formatting
succeeds, but returns timezone error 4997908 when formatting fails. These
behaviors are covered by comparisons with MongoDB 8.0.38.

Validation passes 50,740 new comparisons, 270,129 distinct targeted Python checks,
363 native tests and 77 Node scenarios. The formatter fixture contains 1,618
distinct inputs with 1,510 strings and 108 range errors. Zero BSON timestamps are
stored in nested fields so MongoDB does not replace them with wall-clock time.
The original captures remain retained. Existing date parsing, construction,
extraction, conversion, planner, group and distinct checks form the regressions.

`tests/mongodb/date_to_string_provenance.json` records the tested source, binary,
captures and remaining audits. Native inputs and test bodies match the validated
source snapshot. Test registration and documentation were added after validation. The registered full expectation is 1,618,650 Python
checks including 24 safety checks and 77 Node scenarios. It is not a full-suite
pass. Expressions now have 145 partial and eight pending entries; completion and
inventory audit remain false.


## Calendar operations and hashed keys

`$dateAdd` and `$dateSubtract` support calendar and elapsed-time units, timezone
offsets and month-end clamping. `$dateDiff` counts calendar boundaries with signed
reverse differences and configurable week starts. `$dateTrunc` uses bins anchored
to local midnight at the beginning of 2000. Their classic and native plans retain
the observed differences in null handling, operand evaluation and error order.

`$toHashedIndexKey` preserves MongoDB numeric conversion, ordered BSON fields and
legacy BSON payloads. It defers child optimization and forces classic grouping.
Classic group inputs activate caches in materialized nested BSON values, so
repeated operands retain the same field-cache changes.
Evaluated DBPointer namespaces truncate at the first NUL before size validation
and hashing. Uncached object fields and raw JavaScript scopes retain BSON bytes. Shared values remain shared
while normalization and size validation avoid constructing oversized documents.

| Feature | New comparisons |
| --- | ---: |
| Date addition and subtraction | 114,056 |
| Date differences | 94,512 |
| Date truncation | 95,980 |
| Hashed-key expressions | 31,320 |

The combined checkpoint passes 335,868 new comparisons, 605,997 distinct targeted
Python checks, 370 native tests and 81 Node scenarios. The Python total excludes
70 repeated protocol checks. Focused matrices rerun every candidate case against
sealed MongoDB 8.0.38 captures, with matching test-body and helper hashes. Shared
regressions use both live servers. Calendar fixtures cover 2,275 arithmetic inputs,
3,693 difference inputs and 1,601 truncation inputs. Hash fixtures cover 925 value
encodings and 200 raw BSON encodings.

`tests/mongodb/calendar_hash_provenance.json` binds the tested source, binary,
reference captures and retained failures. Executable inputs and test bodies match the
validated snapshot. Registration and documentation changes have separate hashes. The
registered full expectation is 1,954,518 Python checks, including 24 safety checks,
and 81 Node scenarios. This is not a full-suite pass. Expressions have 150 partial
and three pending entries. Complete compatibility and the inventory audit remain
unfinished.


## Ordinary views and random expressions

View definitions persist in `system.views`. Ordinary views support creation,
catalog listing, `collMod` changes to their source and pipeline, nesting, reads,
count, distinct and foreign lookups. Validation checks cycles, expansion depth
and size, and rejects writes through views. Open cursors retain their expanded
definition across view changes while tracking the underlying collection's
identity. Count and distinct expand into aggregation with aggregation variable
scope. Native count and group filters resolve unavailable builtins before
opening a real source, including an empty collection; absent namespaces and
provably empty filters bypass that step.

`$rand` produces finite doubles in `[0, 1)`. Expressions retain one sample when
bound to a variable and draw again when reevaluated. Lookup caching tracks random
dependencies before constant folding, including random expressions in views.

This checkpoint passes 15792 new comparisons and 70135 distinct targeted
Python checks, plus 375 native tests and 83 Node scenarios. Focused comparisons
reuse sealed MongoDB 8.0.38 replies with identical test bodies and helpers.
Shared regressions and Node scenarios run against both servers. Distinct results
compare the unordered outer result set while retaining BSON types, duplicates
and nested order. Raw captures and unsuccessful attempts are retained in
`tests/mongodb/view_random_provenance.json`.

The registered full-suite expectation is 1970310 Python checks, including 24
safety checks, and 83 Node scenarios. It is not a completed full-suite result.
View collation, protected catalog writes, remaining options and validation,
resource and cancellation behavior, authorization, and distributed execution
still need work. Index and collection modifications through `collMod` remain
pending. Complete MongoDB 8.0 compatibility remains unfinished.


## Index visibility and TTL changes

`collMod` can hide and unhide ordinary ready indexes, add TTL expiration to a
single-field index, and change its expiration interval. Index selection accepts
a name or a key pattern and reports ambiguous patterns. Field parsing preserves
command order. Combined visibility and TTL requests validate before either
change commits. Existing cursors retain their index identity; subsequent queries
respect the new visibility. Hidden indexes still maintain keys, enforce
uniqueness and participate in TTL expiration.

Unhinted bounded array sorts now compare a bounded scan plus a blocking sort
with an ordered whole-index scan when one eligible index supplies both plans.
The trial retains projected values and EOF state across batches. Native fixtures
check work counts and winning plans; differential tests check selective ranges,
directions, limits and mutations after an opening batch. General competing-index
planning and cache promotion for these sort alternatives remain pending.

The find parser also preserves field order when validating view-related options,
collation and batch size. This repairs the collation failure retained from the
parent checkpoint's full run. Diagnostic explain captures guide native fixtures;
this increment does not establish complete explain support.

Catalog changes and plan-cache invalidation commit together. Native tests check
rollback, identity, uniqueness and persistence, and verify that an expiration
batch reads a changed duration before deleting records. TTL replies preserve
their 64-bit old/new fields while catalog durations remain 32-bit integers.

This checkpoint passes 4771 new comparisons and enables 16 retained automatic
sort cursor cases. It passes 57068 distinct targeted Python checks, 378
native tests and 84 Node scenarios. Reference captures, exact test bodies,
source and binary bindings, and failed attempts are retained in
`tests/mongodb/index_modify_provenance.json`.

An expanded regression runner also included the unregistered, explicitly pending
288-case automatic-sort planner matrix. That group failed and its original
result is retained. Separate parent and candidate captures reduce mismatches
from 144 to 114, with no newly failing cases. Thirty multikey cases now match.
The remaining identifier, multikey and competing-index failures stay outside
passing coverage. The other 62 shared regression groups passed. The session-cache activity check
needed the test-server flags used by its established runner. Its original
launcher failure and corrected 24-case pass are both retained.

The registered full-suite expectation is 1975097 Python checks, including 24
safety checks, and 84 Node scenarios. This is not a completed full-suite result.
Unique conversion and preparation, other collection options, document
validation, protected namespaces and remaining command validation, resource,
authorization and distributed behavior still need work. Complete MongoDB 8.0
compatibility remains unfinished.


## Unique-index preparation and conversion

`collMod` accepts `prepareUnique`, `unique`, `forceNonUnique` and `dryRun` for
ordinary ready indexes. Preparation preserves existing duplicates while rejecting
new conflicting keys. An update can retain a conflicting key already owned by
that document. Retention preserves BSON numeric types, signed zero and decimal
representations; NaN representations within one numeric type share retention
semantics. Inserts, updates, upserts, findAndModify and statement execution use
the same enforcement.

Conversion checks existing keys before changing the catalog. Failed conversion
reports duplicate groups in index and record order, preserves identifier BSON
types and applies the reference's diagnostic size boundary. Dry runs leave index
metadata unchanged. Successful conversion clears preparation, and forceNonUnique
removes uniqueness. Index identity survives these changes, so existing cursors
continue. Catalog updates and plan-cache invalidation commit atomically.

`createIndexes` also accepts preparation. Index information preserves option
field order through changes and restart. Existing catalog entries without the
new information field retain their normalized fallback. Native tests cover
rollback, reopen, identity, numeric key retention and exact duplicate diagnostics.

This checkpoint passes 5704 new comparisons against MongoDB 8.0.38, 64405
distinct targeted Python checks across the focused and 75 shared groups, 381
native tests, and all 85 Node driver scenarios. Repeated protocol checks and the
separately repeated unique-index driver scenario are excluded from those totals.
The first candidate's 82 differences remain archived. The second candidate fixes
TTL/preparation catalog order, dry-run errors on views and NaN diagnostic values.
Raw BSON observations, test bodies and binary bindings are recorded in
`tests/mongodb/index_unique_provenance.json`.

The registered full-suite expectation is 1980801 Python checks, including 24
safety checks, and 85 Node scenarios. This is not a completed full-suite result.
The pending competing-index planner matrix remains outside passing coverage.
Collection validators, other collection options, protected namespaces,
authorization, distributed behavior and remaining validation, cancellation and
resource audits still need work. Complete MongoDB 8.0 compatibility remains
unfinished.


## Session TTL catalog repair

The full run of `72cb7e605` failed in the session-cache lifecycle check. Session
maintenance repaired a custom TTL duration in the normalized index specification
but left the new ordered index description unchanged. Subsequent catalog reads
failed with `invalid collection catalog record`. The failed run, its 2564 frozen
inputs and stopped databases are retained.

Session maintenance now updates both representations in the same transaction.
Catalog decoding also recovers the exact stale-expiration format produced by
that code for `lsidTTLIndex` on `lastUse`. Other catalog disagreements still fail
validation. Recovery preserves index identity and the order of existing options.

Two native tests cover repeated expiration changes, retained options, reopen and
the narrow recovery rule. The captured failed database reproduces the old
binary's error; the repaired binary reads it, refreshes sessions and reopens it
successfully. The full 10937-case session suite passes, along with the 5704 unique
index comparisons, 34 catalog regression groups and all 85 Node scenarios.
This checkpoint passes 35510 distinct targeted Python checks and 383 native
tests. Repeated protocol checks and the 24 repeated session-cache activity checks
are excluded from the targeted total.

Evidence is recorded in `tests/mongodb/index_information_repair_provenance.json`.
The registered full-suite expectation remains 1980801 Python checks, including
24 safety checks, and 85 Node scenarios. A full run of the repaired checkpoint is
still required. Complete compatibility and the inventory audit remain unfinished.


## Collection validation

`create` and `collMod` accept `validator`, `validationLevel` and
`validationAction`. Catalog format 3 persists these options with collection
identity and indexes. Existing catalog formats remain readable. Creation retains
whether defaults were supplied explicitly; modifying validation options records
the effective defaults. `listCollections` returns the retained options.

Writes enforce query validators in the storage transaction before changing
records or indexes. Strict validation checks inserts and modified documents.
Moderate validation allows an already-invalid document to remain invalid, while
still checking inserts and changes to previously valid documents. No-op updates
retain the reference behavior. Off disables validation; warn admits a rejected
document and logs its diagnostic. Ordinary writes, bulk writes and
findAndModify carry `bypassDocumentValidation` through to their transactions.

Failure replies preserve the original predicate, failing identifier, clause
indices and considered BSON values. Covered predicates include comparisons,
type and existence checks, membership, regex, modulo, array and bit predicates,
logical combinations, dotted paths and expressions. Expression execution errors
become validation diagnostics; cancellation and deadlines still propagate.
Initial JSON Schema validation covers `required`, `properties` and `bsonType`.
Other schema keywords and general `$jsonSchema` query support remain pending.

The checkpoint passes 2773 new comparisons against MongoDB 8.0.38, 78091
distinct targeted Python checks, 386 native tests and all 86 Node driver
scenarios. The Python total includes unique-index regressions, 75 shared groups
and the session suite, with repeated protocol and session-activity checks
excluded. Native tests compare 104 option cases and 629 validation outcomes as
BSON, and exercise transaction rollback, bypass isolation and durable reopen.
The first candidate's 48 command differences, two failing native tests and
Clippy findings remain retained with its source and diagnostic build.

The registered full expectation is 1983574 Python checks, including 24 safety
checks, and 86 Node scenarios. It is not a completed full-suite result.
Remaining validator syntax, error-size limits, protected namespaces, remaining schema
keywords, combined option precedence, authorization and distributed execution
still need work. Complete MongoDB 8.0 compatibility remains unfinished.


## JSON Schema execution

Collection validators and the `$jsonSchema` query operator share the schema
parser and evaluator. The captured cases cover BSON and JSON type names, enum,
numeric bounds and multiples, string lengths and patterns, array lengths,
uniqueness and item schemas, object properties and dependencies, and logical
schema combinations. Object equality ignores field order recursively while
retaining array order and numeric equivalence. Enum and unique-item membership
use canonical ordered keys and check cancellation during traversal.

The query matcher applies schemas in find, count, distinct, aggregation, write
selection, views and object element matches. Pull operations, array filters and
partial index definitions reject the operator in the reference's restricted
contexts. Partial indexes themselves remain unsupported. Validation diagnostics
retain the original constraints, BSON numeric types, failing properties and
items, logical clauses, and applicable titles and descriptions.

This checkpoint passes 5892 comparisons against MongoDB 8.0.38, 83983 distinct
targeted Python checks, 389 native tests and all 87 Node scenarios. Targeted
regressions include the preceding validation and unique-index matrices, 75
shared groups and the session suite. Repeated protocol and session-activity
checks are excluded from the distinct count. Native fixtures retain 465 schema
parser cases, 2200 value cases and 1292 composition and boundary cases.

The initial candidate's 145 command differences and the second candidate's 146
edge differences remain archived with their source and observations. The first
Node reference attempt rejected distinct under strict Stable API v1; the
corrected scenario uses non-strict v1, with its assertions unchanged. Deadline
experiments retain command outcomes and timings separately from deterministic
conformance totals.

The registered full expectation is 1989466 Python checks, including 24 safety
checks, and 87 Node scenarios. It is not a completed full-suite result. Remaining
BSON cases, schema combinations, parser precedence, diagnostic limits, query
planning, explain output, cache behavior and resource audits still need work.
Complete MongoDB 8.0 compatibility remains unfinished.


## JSON Schema parser precedence

The schema parser checks recognized keywords in the reference's fixed phases,
independently of BSON field order. It rejects unknown and unsupported keywords
in source order before those phases. The original document remains available
for catalog output, query serialization and validation diagnostics. Nested
numeric schemas reject NaN and infinite divisors during the numeric phase.

Two new matrices cover 6400 cases against MongoDB 8.0.38: every ordered pair of
invalid documented or unsupported keywords, plus combinations involving invalid
regular expressions, non-finite divisors, duplicate enum values, exclusive
bounds, nested schemas, dependencies and conflicting type declarations. Both
collection creation and queries are exercised at the root and in properties.
The same captured parser responses are replayed by two native fixtures.

This checkpoint passes 90383 distinct targeted Python checks, 391 native tests
and all 87 Node scenarios. The preceding schema, validation, unique-index,
shared command and session matrices remain passing. Repeated protocol and
session-activity checks are excluded from the distinct count. The original
candidate's 2432 pairwise and 516 semantic differences remain archived. The
first repair's 112 remaining semantic differences are also retained.

The registered full expectation is 1995866 Python checks, including 24 safety
checks, and 87 Node scenarios. It is not a completed full-suite result. Duplicate
fields, additional BSON and schema combinations, parser and diagnostic limits,
query planning, explain output, cache behavior and resource audits remain open.
Complete MongoDB 8.0 compatibility remains unfinished.


## Duplicate JSON Schema keywords

Collection creation and find queries now return MongoDB's parser errors for
duplicate schema keywords. The wire decoder admits duplicate keys only at
identified schema objects. It traverses logical query expressions, elemMatch,
not and nested schema grammar without admitting duplicates in literal values
or property-name maps. Schema parsing checks unknown, unsupported and duplicate
keywords in source order before validating keyword values.

The BSON document decoder retains original field names only when keys repeat.
Clones share that metadata; mutation clears it. Document value equality and
ordinary serialization remain unchanged. A boxed serializer error payload
keeps recursive serialization within the existing thread stack at the original
maximum document depth. Error details and depth limits are unchanged.

The new matrix compares 1260 cases with MongoDB 8.0.38. It covers repeated
keywords, nested properties and ordering against unknown keywords or invalid
annotations in create.validator and find.filter. A native fixture replays the
same captured parser responses. The previous checkpoint's 1260 transport
failures remain archived. The first candidate's native depth failure and its
debugger trace are retained as failed and diagnostic evidence.

This checkpoint passes 109501 distinct targeted Python checks, 394 distinct
native tests and all 87 Node scenarios. The depth regression runs once before
the normal native suite and again within it, giving 395 native executions.
The targeted BSON and sorting gate contributes 17858 checks, including 343
wire-depth checks. Repeated protocol and session-activity checks are excluded
from the distinct Python total. Existing schema, validation, unique-index,
shared command and session matrices remain passing.

The registered full expectation is 1997126 Python checks, including 24 safety
checks, and 87 Node scenarios. It is not a completed full-suite result. Other
command contexts, duplicate property names, literal BSON descendants, further
schema combinations, parser and diagnostic limits, query planning, explain
output and cache behavior remain open. Complete MongoDB 8.0 compatibility
remains unfinished.


## Duplicate schema keywords across commands

The decoder now routes duplicate schema keywords to command parsers in reads,
writes, collection validators, view definitions, aggregation match stages,
facets, lookup pipelines and catalog filters. Array filters and pull updates
reach their existing query restrictions and return the reference's errors.
Failed writes retain the original data, and failed view or validator changes
follow the tested catalog behavior.

Write statements can arrive in OP_MSG document sequences before or after the
command body. The decoder uses the sequence field name to identify statement
grammar. It permits repeated keys only in the identified schema objects and
keeps literal values outside those locations under the existing validation.

The new matrix compares 2160 cases with MongoDB 8.0.38: 1296 inline command
cases across 24 contexts and 864 document-sequence cases. It checks exact error
replies, stored documents and collection metadata after each operation. A
native fixture verifies that all 2160 captured request frames reach command
parsing, including all 864 sequence frames. The preceding checkpoint's 1998
differences remain archived. Repeated reference runs varied collection-catalog
order. The catalog comparison sorts only that final enumeration by unique
name and retains every entry and field. Original captures and initial
order-only mismatches remain archived.

This checkpoint passes 111661 distinct targeted Python checks, 395 native tests
and all 87 Node scenarios. Existing schema, validation, unique-index, session,
BSON, sorting and shared command regressions remain passing. Repeated protocol
and session-activity checks are excluded from the distinct Python count.

The initial 27-context audit also captured 162 cases for partial-index error
text and update or aggregate explain. Those remain unresolved and are excluded
from the new passing matrix; their failed comparisons are retained. Other raw
BSON contexts, duplicate property names, schema combinations, parser and error
limits, schema planning, explain output and cache behavior remain open.

The registered full expectation is 1999286 Python checks, including 24 safety
checks, and 87 Node scenarios. It is not a completed full-suite result. Complete
MongoDB 8.0 compatibility remains unfinished.


## Partial ordered indexes

Ordered indexes now accept the captured partial-filter definitions. Index
builds and writes generate keys only for matching documents. Unique constraints
therefore apply to the indexed subset, and excluded documents do not introduce
multikey paths or parallel-array errors. Updates that change membership maintain
keys in the same transaction as the document. Failed unique writes roll back.
Stored filters and membership survive restart; TTL expiration uses the filtered
date entries. Explicit hints read the indexed subset.

Filter validation runs before predicate folding. It retains explicit logical
nodes for diagnostics, checks the four-level partial-filter limit, and preserves
the observed validation order for query syntax, identifier indexes, TTL, sparse
options and allowed filter operators. Catalog definitions retain the filter,
and equivalent filter definitions participate in index reuse and conflicts.

The new comparison matrix has 1872 option and catalog cases, 96 write sequences,
338 index-conflict sequences, 546 parser and validation-order cases, 1920
collection-state validation cases and 80 parallel-array cases. All 4852
compare with MongoDB 8.0.38. One new Node 7.7.0 scenario checks SDK index creation,
membership changes, uniqueness, replacement writes and hinted reads.

Native fixtures compare 1479 parser results and complete errors. Three successful
requests that reuse the built-in identifier index remain in the command matrix;
their catalog entries are not treated as requested-definition normalization.
The initial fixture mistake, 54 catalog-order and collation-error differences,
and later command validation-order and array-diagnostic differences remain
archived. A further 36 error-context differences exposed TTL normalization
before partial-filter errors on existing collections. The expanded matrix tests
16 TTL values across missing, empty, populated and view namespaces; a native
fixture checks all 1440 non-view command results. Repeated reference runs confirmed that ten failed unique builds
vary only their build and collection UUIDs. The comparison replaces only those
two validated UUIDs in the fixed error prefix, retaining all remaining text,
error fields and document effects. Original captures remain unchanged.
The parallel-array fixture checks 80 insert outcomes and exact array component
names. Separate storage tests check unique-key admission,
transaction rollback, restart, excluded parallel arrays and TTL after membership
changes. All 400 native tests, 116513 distinct targeted Python checks and 88 Node
scenarios pass. Repeated protocol and session-activity checks are excluded from
the distinct Python count. An initial codec launcher omitted its shard argument
and stopped before starting either server; the corrected invocation reran the
codec checks against the same binary. The failed launch remains archived.

At the membership checkpoint, automatic plans excluded partial indexes.
Filter implication, automatic selection, plan-cache behavior, additional option
and raw-BSON combinations, duplicate specification diagnostics and specialized
index families remain open. The original option audit retains 624 hashed-index
cases outside this ordered-index matrix. Nonbinary collation and geospatial
predicates remain unsupported. This checkpoint does not complete index support.
That checkpoint retained a separate automatic-selection audit with 1280 cases and
132 cursor update-visibility differences; all returned document identifiers
matched. Another 320 reference explain cases record index eligibility for the
next implementation. Neither audit is included in the passing counts above.

The full registered expectation is 2004138 Python checks, including 24 safety
checks, and 88 Node scenarios. It is not a completed full-suite result. Complete
MongoDB 8.0 compatibility remains unfinished.

## Automatic sorted partial-index plans

Find and aggregate can now select one eligible ordered partial index for a
sort. Eligibility follows captured MongoDB 8.0.38 rules for comparisons,
existence, membership, logical combinations and exact type predicates.
Independent array predicates keep separate witnesses. An explicit partial-index
hint whose query does not establish eligibility scans the indexed subset
without deriving bounds from that query.

Multikey plans compare bounded scans with blocking sorts against an ordered
whole-index scan. The executor retains each candidate's work, fetched rows,
results and EOF state. Automatic partial-index trials share the existing cache
promotion and invalidation mechanism. Cached plans validate their saved work
budget before reuse. Replanning resets the original scan slot, cardinality,
statistics and buffered rows. Cache keys include sort order, projection, API
mode, index identity and multikey paths. Shape-specific clearing matches both
API modes; catalog changes invalidate the collection's entries.

The new runtime matrix compares 1280 selection cases, 1216 path and array cases,
768 bounded-plan trials, 96 cursor-lifetime cases, 144 error-timing cases,
288 cache-clearing and API cases, 80 replanning cases, 640 compound-index cases,
288 skip/limit cases and 32 memory-pressure cases. The resource cases use
128 MiB of document payload per collection and compare batch contents through
BSON digests, cursor liveness and document identifiers. Cold and cached reads
cover both disk-use policies and both sort directions. These 4832 cases and
one new Node scenario pass against the pinned reference.

Native tests compare 12056 captured eligibility rows and 12 execution-statistics
fixtures. The eligibility rows include repeated logical inputs; they are not
12056 distinct query shapes. The execution fixtures compare candidate work,
results, EOF, fetched records, keys, seeks and duplicate suppression. A separate
storage test forces rejection of a cached plan and checks that the replacement
scan retains its slot and discards the old buffers. The flat-field membership
check does not establish dotted-path equivalence. A retained 128-case reference
audit shows that some dotted negated-null queries return different identifiers
with an index than with a natural scan. The compatibility layer follows the
captured indexed behavior without changing the general matcher.

This checkpoint passes 405 distinct native tests, 97156 targeted Python checks
and 89 Node scenarios. Three focused native reruns, 70 repeated protocol checks
and 24 repeated session-activity checks are excluded from those counts. The
Python total covers the new planning cases, existing partial-index membership,
catalog, secondary scans, views, writes, sessions, BSON and sorting regressions.
It does not reattribute the preceding checkpoint's other focused results to
this binary. Failed candidates and their original captures remain archived.
The first pagination-audit launch stopped before server startup because its
expected case count was wrong; the corrected launch uses the same 288 cases.

At the sorted-plan checkpoint, automatic partial-index selection for
unsorted reads, counts, distinct, writes,
lookup and competition with identifier or additional indexes remains pending.
General OR plans, RID self-intersection and broader compound/merge alternatives
also need further coverage. This checkpoint does not complete index support,
explain output or MongoDB 8.0 compatibility. The original 624 hashed-index option
cases, specialized index families, nonbinary collation and geospatial predicates
remain open.

The registered full expectation is 2008970 Python checks, including 24 safety
checks, and 89 Node scenarios. This is an expectation for a separate full run,
not a completed full-suite result.


## Automatic unsorted secondary-index reads

Find and aggregation can select a single bounded ordinary, sparse or partial
secondary index without an explicit sort. Partial indexes require a predicate
that implies their filter. Hidden or unfinished indexes remain ineligible, and
strict Stable API requests exclude sparse indexes. Identifier bounds and
multiple candidate families retain their existing planner behavior.

The 80-case native fixture records MongoDB 8.0.38's index choices. Runtime tests
add 640 access-path checks, 256 cursor lifetime checks and 144 expression-error
checks. The access-path matrix compares each automatic read with the selected
explicit path within the same engine, then compares hinted index replies across
engines. Natural order is storage-specific. The original raw captures and the
reference explain observations remain available in the evidence archive.

The first candidate incorrectly replaced an identifier-ordered scan after its
sort had been lowered into scan metadata. The codec regression caught 48
differences. The repaired candidate preserves that scan and passes all 146
raw-string storage checks. These focused repeats are excluded from the totals.

The validated candidate passes 406 distinct native tests, 98196 targeted Python
checks and 90 Node scenarios. The native total excludes four repeated focused
tests. The Python total excludes repeated protocol checks and repeated session
activity checks. The 4832 sorted-planning checks and 4852 partial-index membership
checks were replayed against this candidate. These results do not establish a
full-suite pass or complete API support.

After registration, the full runner expects 2010010 Python checks including 24
reference-abort safety checks, plus 90 Node scenarios. Source hashes, failed
candidates, reference captures and validation records are recorded in
`tests/mongodb/index_partial_unsorted_provenance.json`.

At that checkpoint, automatic unsorted multikey bound alternatives,
multiple-index and identifier competition, general OR and intersection plans, broader compound/merge and cache
behavior, complete explain output, remaining
automatic partial-index consumers and specialized indexes remain pending.


## Unsorted partial-index multikey trials and cache reuse

Automatic find and aggregation reads can compare the captured multikey bound
alternatives for a single eligible partial index. Each request reconstructs its
bounds and predicates. The cache retains the winning plan and its work budget,
with the index identity, multikey paths and Stable API mode in the cache key.
Single-plan unsorted reads keep their previous preparation behavior.

The new native fixture records 48 MongoDB 8.0.38 index choices. Runtime coverage
adds 768 plan and cursor comparisons, 288 cache/error comparisons and 80
replanning comparisons. All reference explanations in the first matrix select
the candidate index; 384 cases use explicit hints as controls. The previous
binary differed in 264 automatic cases and no hinted controls. It also differed
in all 288 cache and 80 replanning cases. Those failures remain archived.

The validated candidate passes 407 distinct native tests, 41662 targeted Python
checks and 91 Node scenarios. The native total excludes five repeated focused
tests. The Python total covers the new cases and prior partial-index, catalog,
cache and session regressions, excluding repeated protocol and session-activity
checks. The preceding checkpoint retains its broader runtime results on its own
binary. The new Node case compares cold and cached reads, then updates documents
between cursor batches.

The full runner now expects 2011146 Python checks including 24 reference-abort
safety checks, plus 91 Node scenarios. This is a registered expectation, not a
completed full-suite result. Source and executable hashes, reference captures,
failed baselines and validation records are in
`tests/mongodb/index_partial_unsorted_trial_provenance.json`.

That checkpoint still left ordinary/sparse multikey plans, identifier and multiple-index
competition, general OR and self-intersection plans, broader compound/merge,
cache and resource cases, full explain output and other automatic partial-index
consumers remain pending. Specialized indexes, nonbinary collation and full
MongoDB 8.0 compatibility are still open.


## Unsorted ordinary and sparse multikey trials

Automatic find and aggregation reads can compare captured multikey alternatives
for one ordinary or sparse index, including a point bound competing with a range
bound. Unsorted cursors use this eligibility rule for explicit hints too. Two
point bounds can require RID-ordered self-intersection and remain outside this
rule. At that checkpoint, sorted reads and other consumers retained their previous point eligibility.

The cache uses the index identity, multikey paths and Stable API mode. Each read
reconstructs its bounds and predicates; the cached winner and work budget guide
reuse and replanning. Sparse indexes remain excluded from automatic strict API
planning. Existing partial-index cache behavior remains covered.

The 32-row native fixture checks both index selection and the number of plans
against MongoDB 8.0.38 captures. The new runtime matrices contain 512 plan/cursor,
360 cache/error, 160 replanning, 288 error-timing and 512 cursor-lifetime cases.
The prior binary differed in 224 plan traces, including 48 explicit-hint cases,
all 360 cache cases, all 160 replanning cases, 96 error-timing cases and 400
cursor-lifetime cases. Raw captures and failures remain archived. Lifetime comparisons retain the code and
name of QueryPlanKilled errors; detailed wording remains pending.

The candidate passes 408 distinct native tests, 61,394 targeted Python checks
and 92 Node scenarios. The Python checks include prior partial-index, secondary
scan, catalog/cache, sparse API and session regressions. Totals exclude six
repeated native tests, 42 repeated protocol checks and 24 repeated session
activity checks. Earlier checkpoints retain their results on their own binaries.

The full runner expects 2,012,978 Python checks including 24 reference-abort
safety checks, plus 92 Node scenarios. These are registered expectations, not a
completed full-suite result. Source and executable hashes, reference captures,
failed baselines and validation records are in
`tests/mongodb/index_secondary_unsorted_trial_provenance.json`.

Identifier and multiple-index competition, general OR and self-intersection
plans, broader compound/merge, cache and resource behavior, broader sorted ordinary and
sparse multikey cases, full explain output and other automatic partial
index consumers remain pending. Specialized indexes, nonbinary collation and
complete MongoDB 8.0 API support are still open.


## Sorted ordinary and sparse index alternatives

Find and aggregation reads can select one bounded index and sort its results,
including a sparse index with a single bound assignment. Captured multikey range
and point/range alternatives can each use a blocking sort. Ordinary indexes can
also compare those alternatives with an ordered scan of the whole index. Sparse
indexes do not provide that whole-index fallback.

Automatic trials can promote, reuse and replan cached winners. Cache keys retain
the sort, projection, index identity, multikey paths and Stable API mode. Explicit
hints use the captured bounded alternatives without automatic cache promotion.
The new point/range rule belongs to read cursors; writes, count and distinct keep
their previous point-plan eligibility.

A native fixture checks 32 captured index choices. Another checks 24 candidate
work traces, including limits and collections large enough to reach the trial
budget. The first build caught a renamed fixture path. The next candidate failed
the sparse single-plan selection case; the repaired selector also permits one
bounded scan followed by sorting. Those failures remain archived. Runtime testing then found that a blocking winner
left its cursor open when the limit was smaller than the requested batch. The
repaired cursor closes in that case while retaining the extra EOF pull after a
full batch; the failed candidate and replanning case are retained.

The runtime matrices add 512 plan/cursor, 360 cache/error, 160 replanning, 288
error-timing and 512 cursor-lifetime comparisons. The baseline binary differed
in 330, 270, 136, 96 and 312 cases respectively. Raw captures and explain replies
remain available. Lifetime comparisons retain the code and name of
QueryPlanKilled failures; detailed wording remains pending.

The validated candidate passes 410 distinct native tests, 75,420 targeted Python
checks and 93 Node scenarios. The totals exclude eight repeated native tests,
70 repeated protocol checks and 24 repeated session-activity checks. Regressions
cover prior unsorted and partial-index behavior, secondary scans, catalog/cache,
sparse API, writes, sessions and 5,040 view/builtin cases. Earlier checkpoints retain their other results
on their own binaries.

The full runner expects 2,014,810 Python checks including 24 reference-abort
safety checks, plus 93 Node scenarios. These are registered expectations, not a
completed full-suite result. Source and executable hashes, retained failures and
validation records are in `tests/mongodb/index_secondary_sorted_trial_provenance.json`.

Identifier and multiple-index competition, general OR and self-intersection,
broader compound/merge, cache and resource cases, full explain output and other
automatic partial-index consumers remain pending. Specialized indexes, nonbinary
collation and complete MongoDB 8.0 API support are still open.


## Hashed indexes with binary collation

Single and compound hashed indexes store MongoDB-compatible signed 64-bit hash
keys while retaining the original BSON values for document filtering and distinct
reads. Equality and IN bounds use hashed points; hash collisions always retain
the original predicate. Hashed components do not provide value-range ordering.
Captured key-pattern hints include a secondary hashed `_id` index beside `_id_`.
Sparse and partial membership, key-changing writes and array rejection are
covered. Arrays along any indexed compound path are rejected; arrays inside a
whole embedded object are hashed as part of that object.

Unique hashed definitions are rejected. `prepareUnique` can protect hash buckets
against new collisions, with duplicate admission and conversion error ordering
matching the captured cases. Hashed TTL metadata is accepted, but the expiration
worker skips those indexes. Four server starts verify durable keys, membership
changes, collision-bucket reads, delete/reinsert ordering and rejected arrays.
Two TTL cycles use expiring ordinary indexes as controls and confirm that hashed
indexes retain their documents.

The registered matrices add 5,947 command comparisons, 96 restart cases and 12
TTL-cycle checks. Native fixtures cover 240 key/membership cases, 204 definition
cases, six TTL definitions and 944 stored-value hashes, including raw BSON.
The root zero timestamp is excluded from the fixed-hash fixture because insertion
assigns its value; it remains in the 945-case wire matrix. The tested candidate
passes 414 distinct native tests, 81,475 targeted Python checks and 94 Node
scenarios. Totals exclude 15 repeated native tests, 70 repeated protocol checks
and 24 repeated session-activity checks. Earlier checkpoints retain their other
results on their own binaries.

Comparisons retain BSON types and embedded field order while canonicalizing
reply envelopes, generated UUIDs and cursor identities. For reference blocking
sorts, tied rows may permute only when complete sort keys match, the exact BSON
document multiset is unchanged and cursor batch shapes agree. Index-satisfied
sorts are compared exactly, including MongoDB's captured single-hash-bucket
sort elision. A separate 1,536-case matrix adds unique identifier tie-breakers.

The discovery captures retain 143 failed-array-build differences in collection
scan progress wording. Registered checks compare their code, name, namespace and
causal path but omit that validated progress clause. Mako's builder still scans
identifier order; full natural-order build diagnostics remain pending. All 48
nonbinary-collation definition probes remain outside registration; 24 differ and
24 fail earlier index validation. Full hashed explain output, broader planner
and concurrent-build behavior, other index families and complete MongoDB 8.0
support remain open. The command inventory stays at 40 partial and 120 pending.

The full runner expects 2,020,865 Python checks including 24 reference-abort
safety checks, plus 94 Node scenarios. These are registered expectations, not a
completed full-suite result. Exact source and executable hashes, raw captures,
retained failures and validation records are recorded in
`tests/mongodb/index_hashed_provenance.json`.


## Count builtin variables after timestamp writes

Collection `count` queries leave `$$NOW`, `$$USER_ROLES` and `$$CLUSTER_TIME`
uninitialized. Evaluation raises MongoDB's unavailable-builtin error, while an
empty scan or an optimized dead branch can avoid the reference. View count keeps
its aggregation context. Timestamp-producing writes still initialize the clock
used by ordinary find projections and aggregation.

`$$JS_SCOPE` is recognized as an unavailable builtin. Its error is deferred to
the appropriate planning or execution phase instead of rejecting the variable
during parsing. The new registered query matrices cover 9,624 cases across
missing, empty and populated collections, views, `_id`, ordinary, sparse and
hashed hints, and controlled timestamp writes. A native fixture independently
replays 6,600 count commands from fresh state.

The candidate passes 415 distinct native tests, 67,746 targeted Python
comparisons, 14 protocol checks and all 94 Node scenarios. One repeated native
fixture test is excluded from the native total. Runtime regressions cover count,
variable scopes, timestamp updates and views. The 5,040-case view/builtin matrix
now passes after timestamp activation. Clippy also passes. Earlier checkpoint
results remain attached to their own executable hashes.

The old full-run count failures also reproduced on the hashed-index checkpoint
after timestamp writes. Its isolated fresh-server pass did not establish a fix.
The warmed baseline, failing native prototype and raw differential captures are
retained in `tests/mongodb/count_builtin_clock_provenance.json`.

A separate 1,152-case expression-context probe still has ten differences in
native group builtin preparation. The entire probe remains discovery evidence,
outside registered coverage, and is the next implementation target. Full API
compatibility and the inventory audit remain incomplete. The full runner now
expects 2,030,489 Python checks including 24 safety checks, plus 94 Node scenarios;
these expectations are not a completed full-suite result.


## Native group builtin preparation

Native group plans check unavailable builtin variables before consuming input,
including existing empty collections and source predicates with a proven empty
result. Missing namespaces bypass this preparation, and classic group plans keep
their evaluation-time behavior. Dead branches are optimized before these checks.
Error priority follows the source predicate, group key, accumulator input and
initializer order observed in MongoDB 8.0.38.

The registered matrices add 7,920 comparisons: 6,720 group cases, 48 error-priority
cases and all 1,152 expression-context cases retained at the preceding checkpoint.
Both native fixtures replay the group and priority cases from fresh state through
timestamp activation. The 300 group baseline differences and ten context
differences are repaired in these matrices, with no omitted cases or error fields.

The candidate passes 417 distinct native tests, 102,837 targeted Python
comparisons, 14 protocol checks and all 94 Node scenarios. Two repeated native
fixture tests are excluded from that total. Group, accumulator, variable-binding,
count and view regressions pass, as does Clippy. Earlier checkpoint results remain
attached to their own executable hashes. Reference captures, baseline failures,
source bindings and validation records are retained in
`tests/mongodb/group_builtin_provenance.json`.

The inventory remains at 40 partial commands and 120 pending commands. Full
MongoDB 8.0 compatibility and the inventory audit remain incomplete. The full
runner expects 2,038,409 Python checks including 24 safety checks, plus 94 Node
scenarios; these are registered expectations, not a completed full-suite result.
Secondary-index explain support remains the next planned feature.


## Scalar secondary find explain

Find explain now reports and executes single scalar ordinary, sparse, partial and
hashed index scans. The plan retains BSON bounds and original-value predicates
for hash collisions. Partial-filter guarantees remove redundant FETCH clauses
when the leading index predicate is usable. A plan with no remaining filter skips entries before
fetching documents. Query descriptions use canonical matcher order; bounded FETCH
filters retain access-plan order.

The reported index, fetch, skip, projection and limit stages execute their own
work steps. Their counters come from index entries, actual document fetches and
stage outcomes. Explain consumes those steps without registering a client cursor.
The implementation distinguishes simple and computed projections and omits
`multiKeyPaths` for hashed indexes, as observed in the reference.

The 3,456-case matrix compares all three verbosity levels, empty and populated
collections, projections, pagination, null/missing fields and hash collisions.
Its BSON fixture passes natively and the live Python comparison passes against
MongoDB 8.0.38. The new Node scenario checks 216 forward and six reverse explains,
sessions and the absence of getMore commands. Seven deliberate changes to counts,
filters, bounds, stage types and required metrics are rejected by the comparator.
Timings, yields, server/build metadata, engine parameters and cache/shape hashes
remain outside those comparisons; raw replies are retained.

Validation passes 418 distinct native tests, 16,449 targeted Python comparisons,
14 protocol checks, Clippy and all 95 Node scenarios. The one focused native replay
is excluded from the distinct total. Failed prototype fixtures and the diagnostic
executable remain bound to their own inputs. The final source and runtime evidence
are recorded in `tests/mongodb/secondary_explain_provenance.json`.

Covered and multikey plans, merge/trial explanations, secondary blocking sorts,
broader endpoints and predicates, failure/resource/cancellation audits and other
explain commands remain pending. The command inventory remains 40 partial and
120 pending, with complete compatibility and the final audit still open. The full
runner expects 2,041,865 Python checks including 24 safety checks and 95 Node
scenarios; these are expectations, not a completed full-suite pass.


## Multikey secondary find explain

Single multikey find plans now report the stored array paths for ordinary,
sparse and partial secondary indexes. Those paths remain marked after deleting
array records or emptying the collection. The index scan counts duplicate checks
after checking bounds and counts discarded duplicate records separately.
Explain uses those counters during its actual scan.

The 2,592-case Python matrix covers single and compound keys, nested array paths,
null and missing fields, equality, ranges and disjoint points, pagination,
computed projections and all three verbosity levels. It checks plans and work
counts with array records present, after deleting them and after deleting every
record. All cases pass in a native BSON replay and through live Python clients.
The new Node scenario checks 324 explains across the same deletion states plus
18 scans in ascending or descending order, sessions and cursor cleanup.
Eleven deliberate comparator mutations fail, including changed multikey flags,
path metadata and duplicate counters. Timings, yields, server/build metadata,
engine parameters and cache/shape hashes remain outside the comparisons;
raw replies are retained.

Validation passes 419 distinct native tests, 19,989 targeted Python comparisons,
14 protocol checks, Clippy and all 96 Node scenarios. The one focused native replay
is excluded from the distinct total. A stalled whole-tree copy was stopped before
any edits or build. Its replacement extracts the verified source archive and
links unchanged workspace metadata to the sealed parent candidate. The production
inputs themselves are separate files. Source and runtime evidence are recorded in
`tests/mongodb/multikey_explain_provenance.json`.

Covered plans, merge/trial explanations, blocking sorts, broader multikey query
shapes and endpoints, failure/resource/cancellation audits and other explain
commands remain pending. The command inventory remains 40 partial and 120 pending.
Complete compatibility and the final inventory audit remain open. The full runner
expects 2,044,457 Python checks including 24 safety checks and 96 Node scenarios;
these are expectations, not a completed full-suite pass.


## Array access diagnostics and indexed explain failures

`$arrayElemAt`, `$first` and `$last` now name the operator and the invalid BSON
type in array-operand errors. `$arrayElemAt` also identifies a nonnumeric index
and renders an invalid numeric index in its integer-range error. The change uses
the existing type and number formatters. Evaluation order, nullish short circuits,
error codes and command-context prefixes stay covered by the reference cases.

A 1,440-case matrix compares find and aggregate replies with field and literal
operands. It covers BSON types, missing values, nonfinite and out-of-range indices,
and which error wins when both operands are invalid. Before the fix, 1,104 cases
differed only in error text. A separate 1,440-case matrix compares indexed explain
plans and execution failures for scalar, hashed, compound and multikey scans.
It covers expressions in filters and projections, empty collections, pagination
and all three verbosity levels. Its 112 explain differences and 168 find differences
were also confined to array-access error text. The matrices now pass as native
replays and live Python comparisons.

Validation passes 421 distinct native tests, 35,222 targeted Python comparisons,
14 protocol checks, Clippy and all 97 Node scenarios. The two focused native replays
are excluded from the distinct count. The new SDK scenario checks 372 operations,
including 108 explains, write rollback and sessions. Seven diagnostic comparator
mutations and sixteen explain comparator mutations fail. Explain timings, yields,
server/build metadata, engine parameters and cache/shape hashes remain outside the
comparisons. Original replies are retained. Source and runtime evidence are bound
in `tests/mongodb/array_access_diagnostic_provenance.json`.

Broader parser, BSON, resource, cancellation and concurrency audits remain open,
as do covered plans, merge/trial explanations, blocking sorts and other explain
commands. The command inventory remains 40 partial and 120 pending. Complete
compatibility and the final inventory audit remain open. The full runner expects
2,047,337 Python checks including 24 safety checks and 97 Node scenarios; these
are expectations, not a completed full-suite pass.


## Merged secondary index explanations

Hinted sorted merges over point-prefix products now report `SORT_MERGE` with an
`IXSCAN` child for each prefix. Reads and explain use the same work-step executor.
It fills one missing head at a time, applies branch and merge duplicate checks,
and selects the next head through the existing fallible heap helpers. Branches
follow scan direction, with the first prefix field varying fastest. Retained keys
and record references continue to use the byte-bounded spill store.

The reference matrix has 1,944 cases across three compound index patterns,
ordinary/sparse/partial options, empty/scalar/multikey data, residual filters,
range bounds, computed projection, both sort directions, pagination and all three
verbosity levels. Before the change, every explain returned unsupported and 342
find replies differed in branch ties. Native replays now compare all explain
plans and counters, plus the exact find replies. The live comparator retains
branch order, BSON predicates, bounds, sort patterns, duplicate counts and work
counts. All seventeen deliberate comparator mutations fail.

The first candidate passed all 1,944 find fixtures but failed 684 explain fixtures.
Its generic EOF shortcut skipped the final calls through projection, skip and
limit stages. The corrected candidate short-circuits an exhausted FETCH while
those wrappers still pull their child. The failed source and results are retained.

Validation passes 423 distinct native tests, 26,937 targeted Python comparisons,
14 protocol checks, Clippy and all 98 Node scenarios. The two focused native replays
are excluded from the distinct count. The new SDK scenario checks 972 explains and
324 finds with sessions and one-document batches. Existing merge checks exercise
mutation, index invalidation, large keys, spilling and the prefix explosion limit.
Source and runtime evidence are bound in `tests/mongodb/merge_explain_provenance.json`.

Covered plans, trial explanations, blocking sorts, other explain commands and the
broader error, resource, cancellation and concurrency audits remain open. The
command inventory remains 40 partial and 120 pending. Complete compatibility and
the final inventory audit remain open. The full runner expects 2,049,281 Python
checks including 24 safety checks and 98 Node scenarios. These are expectations,
not a completed full-suite pass.
