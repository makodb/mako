# MongoDB 8.0 compatibility

This crate implements a growing subset of the MongoDB 8.0 client API over Mako's
native Rust STO/RocksDB storage. Full support is an active goal. The current
server is a local development deployment. Clients can authenticate with SCRAM
or with X.509 client certificates over TLS.
Use `--auth` to enable access checks. The default permits anonymous access.
Use `--noscripting` to disable server-side JavaScript. Keep this development
server on a trusted network, especially when scripting is enabled.
The default deployment is standalone. For driver development with a single
voting member, start with a stable address and a dedicated data directory.

```sh
mako-mongodb --dbpath /tmp/mako-rs --bind 127.0.0.1:27018 --replSet rs
```

Connect directly to initialize the set once. The member must refer to this
listener. Restart with the same set name, data directory and port.

```python
from pymongo import MongoClient

with MongoClient("mongodb://127.0.0.1:27018/?directConnection=true") as client:
    client.admin.command({"replSetInitiate": {"_id": "rs", "members": [
        {"_id": 0, "host": "127.0.0.1:27018"}
    ]}})
with MongoClient("mongodb://127.0.0.1:27018/?replicaSet=rs") as client:
    print(client.admin.command("hello")["primary"])
```

The configuration, election term and applied time survive a restart. The
single-member profile cannot replicate to peers or provide failover.
Multi-member configurations and forced reconfiguration are rejected.
Driver retryable writes are enabled for acknowledged inserts, single-row
updates and deletes, `findAndModify` and `bulkWrite`. Mako commits each
changed statement and its saved reply together. A retry can arrive on
another connection, include new statements or follow a server restart.
The current profile retains history beyond session expiry and has a
32 MiB native limit including keys, indexes, a reply and session records.
Cross-command statement reuse and complete error precedence need more work.

For one voting member, `w: 1` and `w: "majority"` can both succeed.
A larger count or an unavailable tag mode produces `writeConcernError`
after application. Check the result before issuing a new write. Index
builds check `commitQuorum` before any catalog changes. The member also
checks modes configured through `settings.getLastErrorModes`.
Use `setDefaultRWConcern` and `getDefaultRWConcern` on the primary
to manage defaults across restarts. The previous write concern applies
to a settings change unless the request supplies one. After an
acknowledgment error, read the defaults again before retrying.
The current member has one committed view for local and majority reads.

In the single-member profile, an explicit session can start a multi-command
transaction and commit or abort it from another connection. The server
pins a native snapshot, stages data and index changes and rechecks
conflicts at publication. A write conflict carries the driver's
`TransientTransactionError` label. Retrying a committed write transaction
after restart returns its decision. Uncommitted writes are discarded.
The default transaction lifetime is 60 seconds. Set
`transactionLifetimeLimitSeconds` at startup or with `setParameter`
to change the lifetime of new transactions. Idle transactions expire
in the background. `serverStatus.transactions` reports open, committed
and aborted transactions along with retryable command and statement counts.

```python
with MongoClient("mongodb://127.0.0.1:27018/?replicaSet=rs") as client:
    with client.start_session() as session:
        with session.start_transaction():
            client.shop.orders.insert_one({"item": "book"}, session=session)
            client.shop.totals.update_one(
                {"_id": "book"}, {"$inc": {"count": 1}}, upsert=True, session=session
            )
```

Snapshot reads use up to 1,024 recent committed positions for five minutes
by default. `minSnapshotHistoryWindowInSeconds` controls the time window
at startup and at runtime. The position limit still applies.
An open cursor retains its own position. Historical lookups can return
`SnapshotTooOld` after eviction or restart. Concurrent writes to shared
index pages or allocation counters can cause additional write conflicts.
Prepared and distributed transactions, complete option and validation
coverage and automatic failover remain open.

A member records committed writes in the capped `local.oplog.rs` collection.
The log shares the storage transaction with the data and survives restart.
Use a tailable cursor to follow new entries. A committed multi-command
transaction produces an `applyOps` entry. Aborts produce no entries and
retrying a recorded statement does not duplicate the write. To append a
marker, run `client.admin.command("appendOplogNote", 1, data={"point": 1})`.
The log currently retains up to 256 MiB. Exact payloads for internal writes,
multi-entry transaction splitting, rollover settings, peer replication and
rollback remain open.

Run `bash scripts/test_mongodb.sh replica` for PyMongo and Node.js discovery,
configuration, concurrent retries, lost replies, snapshot cursors,
transaction callback retries, expiration, log records and restart checks
against MongoDB 8.0.38.

PyMongo and the Node driver can watch one collection, a database or the
single member. Save the resume token after processing the corresponding
event. A stream can restart from a saved token while the local oplog still
holds the event. Use `start_after` to restart after invalidation.

```python
with client.shop.orders.watch(full_document="updateLookup",
                              max_await_time_ms=500) as stream:
    client.shop.orders.insert_one({"sku": "book"})
    event = next(stream)
    saved = event["_id"]

with client.shop.orders.watch(resume_after=saved, max_await_time_ms=500) as stream:
    print(stream.try_next())
```

Use `show_expanded_events=True` for index and DDL events. The stream
accepts filters and per-document transformations that preserve the token.
Enable `changeStreamPreAndPostImages` on the collection to request
historical images with `full_document="required"` and
`full_document_before_change="required"`. Each update can then return its
exact post-image even if a later update or delete has already committed.
The `whenAvailable` mode returns null when the corresponding image is
absent. Images expire with the log entry or through the background TTL
pass if `changeStreamOptions.preAndPostImages.expireAfterSeconds` is set.
To receive oversized changes, end the watch pipeline with
`{"$changeStreamSplitLargeEvent": {}}`. The server packs top-level
fields into fragments. Each fragment has its own resume token and
`splitEvent` sequence information. Keep that stage when resuming from
a fragment. A single oversized field still fails. Some BSON token
encodings, internal sources and failover still need work.

The [implementation plan](../../docs/architecture/mongodb-8-plan.md) records the
remaining stages. The [compatibility inventory](../../tests/mongodb/compatibility.json)
lists 162 command reference entries, 32 query operators/modifiers and 22 update
operators/modifiers, 153 expressions and 48 aggregation stages, and explicitly
marks incomplete support.
Command options and operator inventories still need a full audit.

`$unionWith` can append a collection, a view, or a pipeline starting with
`$documents`. The branch streams through the same cursor as the original
pipeline. Duplicates are retained. Use a final `$sort` for deterministic
ordering. The [inventory](../../tests/mongodb/compatibility.json) tracks
unsupported branch stages and remaining validation and execution gaps.

`$redact` supports `$$KEEP`, `$$PRUNE` and `$$DESCEND` for filtering entire
documents or nested content. A rule can compare fields on the current object
with the original input through `$$ROOT`. Arrays retain their nesting when
embedded documents are removed.

`$sample` selects rows without replacement using random sort keys. It honors
`allowDiskUse` through the aggregation sorter. Small samples still scan the
input collection. Use `{ $meta: "randVal" }` in a following projection to read
the sample key. An ordinary document field named `randVal` stays independent.

A leading `$collStats` stage returns the namespace, server host and local
time. Request `count: {}` for a snapshot count or `storageStats: { scale: 1 }`
for collection and index sizes. Physical sizes reflect Mako storage.
Use `latencyStats: { histograms: true }` for namespace operation totals,
elapsed microseconds and histogram bins. The listener keeps up to 8,192
namespaces. Each update and delete is timed separately. Consecutive bulk
inserts into one namespace count as a batch. Use `queryExecStats: {}` for
total and non-tailable collection scans. Opening a cursor counts a scan
once, including a zero-sized first
batch. The scan counters follow the collection through index changes and
reset when it is recreated or the store reopens.

`$indexStats` lists index specifications with their host, start times and
64-bit access counters. A selected user plan counts once when its cursor
opens, even with a zero-sized first batch. Further batches, index maintenance
and explain leave that counter unchanged. The counters reset on server restart,
index replacement or a change to an index definition. Use an explicit sort
to compare entries by name. Differences in planner choices and coverage of
nested queries can affect the totals.

`$graphLookup` follows scalar or array links across a collection or view.
Use `restrictSearchWithMatch` to filter the traversal, `maxDepth` to bound
it and `depthField` to record the distance starting at zero. Each input
visits a given foreign `_id` once. Use `$sortArray` to order the results.

`$bucketAuto` divides the input into approximately equal groups and keeps
equal keys together. Its default output contains the bounds and a count.
Use `output` for accumulators and `granularity` for preferred numeric
boundaries. Order-sensitive accumulators use the original input order
within each bucket. Sorting can spill to disk when disk use is enabled.

`$densify` fills gaps in numeric and UTC date sequences. Use
`partitionByFields` to keep separate sequences for each key. The range
accepts `"full"`, `"partition"` or a pair of bounds with an exclusive
upper endpoint. Equal endpoints produce no new rows. For dates, supply
an integral step and a time unit. Generated rows contain the partition
fields and the densified field. Add a final `$sort` when order matters.
The input sort can spill. Partition state has an estimated 100 MiB limit
and the stage checks a 500,000-document generation limit.

`$fill` replaces missing or null values with an expression, the previous
non-null value (`locf`), or a linear interpolation between two observed
values. Use a single numeric or date sort field for linear interpolation.
Partition boundaries reset the observations. A value-only fill preserves
the incoming order. Sorts can spill to disk, but rows awaiting an
interpolation endpoint have a 100 MiB memory limit.

`$setWindowFields` supports `$rank`, `$denseRank`, `$documentNumber`, `$locf`,
`$linearFill` and `$shift`. Use `$shift: {output: "$v", by: -1, default: 0}`
with `sortBy` to read the previous row's value in each partition. Positive
offsets look ahead. Missing values and offsets outside the partition use
the default, while an explicit null stays null.

For an exponential moving average, specify `sortBy` and use
`$expMovingAvg: {input: "$v", N: 3}` or supply `alpha` between zero and
one instead of `N`. Each partition starts with its first numeric value.
Missing and nonnumeric values leave the average unchanged.

For document or range windows use `$sum`, `$count`, `$avg`, `$min`, `$max`, `$first`,
`$last`, `$push`, `$addToSet`, `$stdDevPop` or `$stdDevSamp`. To select several values,
use `$firstN`, `$lastN`, `$minN` or `$maxN` with `{input: "$v", n: 3}`. Omit
`window` for a whole partition. With a sort key, use
`window: {documents: ["unbounded", "current"]}` for running totals.

To rank the rows inside a window, use `$top`, `$bottom`, `$topN` or
`$bottomN`. For example, `$topN: {sortBy: {score: -1, _id: 1}, output: "$name", n: 3}`
returns up to three names in descending score order. The stage's outer
`sortBy` determines window membership. Include a unique field in each
sort pattern when tie order matters.

Use `$covariancePop: ["$x", "$y"]` for population covariance or
`$covarianceSamp: ["$x", "$y"]` for sample covariance. Only pairs of
numeric values contribute. A single finite pair gives zero for population
covariance and null for sample covariance. Moving sums and averages track
the numeric types, NaNs and infinities still in the frame.

Use `$median: {input: "$v", method: "approximate"}` for a median. For
multiple percentiles, use `$percentile` with the same options and a
constant probability array such as `p: [0.1, 0.5, 0.9]`. If set order
matters, sort the result of `$addToSet` explicitly with `$sortArray`.

With a single numeric sort field, `$derivative: {input: "$v"}` computes the
change in the endpoints' values divided by their sort-key difference.
Supply explicit window bounds. Equal endpoint keys give null.
`$integral: {input: "$v"}` adds the trapezoid areas between consecutive
measurements. For a date sort field, put the time unit inside the operator,
as in `$integral: {input: "$v", unit: "hour"}`. This unit controls the
result independently of the unit used for range bounds.

For a range, sort by a single ascending numeric or date field. For example,
`window: {range: [-2, 0]}` includes numeric keys from two below the current
key through the current key. A zero offset includes ties. The string
`"current"` stops at the current row. For dates, use integer offsets and
specify a unit, as in `window: {range: [-1, 0], unit: "month"}`. Calendar
arithmetic uses UTC. Range frames and some document frames buffer the
partition and can rescan inputs for each output. The window buffer is
limited to 100 MiB and cannot spill to disk.

A terminal `$out` replaces an ordinary or time-series collection in the same or another
database. The source is read into an anonymous BSON file. The destination's
indexes, default collation and validation options apply to the replacement.
Publication uses one native write transaction, which limits the size of a job and
can delay other writes. Use an explicit sort when reading back the results.

For a new time-series target, use
`{$out: {db: "metrics", coll: "samples", timeseries: {timeField: "at", metaField: "site"}}}`.
For an existing time-series collection, omit `timeseries` to keep its settings.
If specified, options must match the destination. With a zero-sized first batch
the executor checks the destination when the cursor advances. A failed output
leaves its prior contents intact, including for an invalid window that MongoDB
8.0.38 can reject after replacing the target.

A terminal `$merge` matches by `_id` or by fields covered by a unique index.
An explicit `on` requires a unique index with the aggregation's collation
on an existing destination. A hidden index can establish uniqueness.
The destination's default collation governs matching and update pipelines.
The stage can merge, replace, keep or reject an existing document, or run an
update pipeline with `$$new` bound to the incoming document. The source
uses the same temporary file as `$out`. Each destination write commits
independently, so a failed command can leave some rows updated.

GridFS clients can exchange files between PyMongo and Node. The legacy
`filemd5` command reads indexed chunks in sequence and returns `numChunks`
and `md5`. It supports custom bucket roots. Strict Stable API v1 rejects
the command. Sharded partial checksums remain unsupported.

BSON field names, string payloads and accepted legacy text values retain their
original bytes in the server's BSON representation. Targeted tests cover reads,
writes, indexes, expression values, spills and restart. Generic Serde conversion
rejects raw names and values explicitly. Remaining representation and operator
audits are tracked below.

## Run the tests

Initialize the Rust workspace's Lion dependency in a fresh worktree:

```sh
git submodule update --init src/srpc/third-party/lion
```

Use the repository's build image with Rust 1.97.1, system RocksDB, Python 3.12,
and pip. Tests run inside the container, as required by `CLAUDE.md`:

```sh
# While editing: select a test module or test name.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh focused merge_explain_tests

# Capture cursor and single-reply commands on MongoDB and replay them in memory.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh capture window fill densify validate_metadata

# Record a new reference suite while the Rust implementation is in progress.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh record cluster_parameters

# Repeat a captured trace without starting a database server.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh replay /mako-target/mongodb-captures/window.hex

# Replay checked-in traces by suite name using the in-memory backend.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh replay tailable map_reduce js_accumulator
scripts/mongodb_container.sh bash scripts/test_mongodb.sh replay --all

# Compare selected driver suites against the pinned MongoDB and Mako servers.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh compare union_with lookup_pipelines

# Exchange GridFS streams and check legacy checksums and command discovery.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh compare gridfs_cases filemd5_cases node_discovery
scripts/mongodb_container.sh bash scripts/test_mongodb.sh compare node_all

# At a checkpoint: native tests, formatting, Clippy, and build.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh native

# With drivers provisioned: small PyMongo/Node and durable-reopen checks.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh smoke

# Exercise role checks, isolation, TLS, certificate rotation and durable restart.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh security

# Stage the changes to test first. Keep editing during the checkpoint.
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh checkpoint tailable_cases tailable_runtime node_tailable

# At a compatibility milestone: include live differential and driver suites.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh full
```

The no-argument wrapper still runs the full suite. Focused mode rejects filters
that match no tests. Captured reference fixtures execute the real command code
in process. They need neither a Mako cluster nor a running MongoDB reference
server. Real-storage variants still exercise local STO/RocksDB.
Reuse the same target directory to avoid rebuilding dependencies.

If the main Cargo directory is on network storage, set
`MAKO_MONGODB_FAST_TARGET_DIR` to a separate writable directory on local
storage. For example, run the following from the checkout.

```sh
MAKO_MONGODB_FAST_TARGET_DIR="$HOME/.cache/mako-mongodb-fast" \
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh focused window_statistics_reference
```

The first run builds a separate incremental library test cache. Subsequent
`focused`, `replay` and `capture` invocations using this setting can reuse it.
These builds omit debug symbols and retain debug assertions. The primary
target still holds captured traces, drivers and the reference server.
`native`, `compare`, `smoke`, `security` and `full` use the regular Cargo settings.

Use `--staged` on the wrapper to run against a read-only copy of the Git
index, including its recorded Lion revision. Stage new tests and fixtures
along with the code. The wrapper prints the tree ID and embeds it in the
server build. Unstaged and untracked edits stay outside the snapshot.
The snapshot is removed on exit. Staged builds, logs and results go under
`staged/` in the corresponding target directory. Staged and ordinary runs
share provisioned tools, PCRE2 and the capture directory. Avoid recording
the same suite concurrently.

With drivers and MongoDB provisioned, `checkpoint SUITE...` runs formatting,
native tests, strict Clippy, a single server build, the named live suites,
both driver smoke tests, security checks and the gap report. Run `full` for
the complete live matrix.

For pipeline, command and wire suites, `capture NAME...` calls `capture` from each
`tests/mongodb/NAME_cases.py` twice on a disposable reference server.
It checks the pinned server version and rejects empty or changing results.
The in-memory executor compares ordered BSON, batch boundaries and errors.
The files in `/mako-target/mongodb-captures` persist even when the Mako
comparison fails. Capturing leaves the checked-in fixtures untouched.

`record NAME...` performs the same two reference runs and stability checks
without invoking Cargo. Use it to develop expected replies independently
of a Rust build. A successful recording establishes the reference behavior
only. Run `replay` on those files or use `capture` for the Mako comparison.

Wire fixtures preserve the OP_MSG request bytes, reply flags, response ID
and ordered BSON body. Capture and live comparison also send a second request
to check connection reuse after each command. Use `capture deployment_wire`
to record duplicate fields and other requests that a driver would rewrite.

`replay FILE...` reads these traces at runtime. A bare suite name such as
`window` resolves to `crates/mako-mongodb/tests/fixtures/window.hex`.
The runner snapshots the selected files before building. `replay --all`
selects the registered command and cursor traces. Up to four workers
run independent traces in fresh stores. A command suite can opt into
`capture_commands(..., independent_setups=True)` when every setup begins
a self-contained sequence. Parallel replay can run these sequences on
separate workers. Commands in a sequence always run in capture order.
Use `env MAKO_MONGODB_REPLAY_JOBS=1` before `bash` inside the container
for serial replay with one store for the entire trace. Native and
ordinary Rust fixture tests also replay the whole trace in order.
Set `MAKO_MONGODB_REPLAY_DIFFS=1` to print the first differing BSON
field or array position for every mismatch. The comparison still checks
the entire encoded reply, including field order and numeric types.
The library tests also read large fixtures on demand. Edits to these
files can reuse the compiled test binary.
Use `focused window_reference` to check the committed window cases on both
the in-memory and native backends.

After provisioning with the full suite, `compare` starts both servers in
temporary directories and runs only the named suites. Use `compare --help`
for available names. The result in `$CARGO_TARGET_DIR/mongodb-compare/result.json`
records the server binary hash, reference version and numbers of comparisons.

For independent live suites, set `MAKO_MONGODB_COMPARE_JOBS` inside
the container to run groups of up to four suites on disposable pairs
of servers. The aggregate sort trial suite also splits by independent
schema. Each group has isolated server data and separate logs under
`mongodb-compare/group-N/`. The combined result requires a consistent
reference version and Mako executable hash. The default of one keeps
the original single server pair and suite order. Keep that setting when
checking shared state or running large memory tests.

```sh
scripts/mongodb_container.sh env MAKO_MONGODB_COMPARE_JOBS=2 bash scripts/test_mongodb.sh compare explain_find explain_sort node_discovery node_explain_reads
```

For a full run, `MAKO_MONGODB_INTEGRATION_JOBS` independently controls
the process count for the families in `integration.py`'s `INDEPENDENT`
table. These suites also accept individual selection with `compare`.
The serial default uses the original shared servers and suite order.
With more workers, each group opens its own servers. The 60 regex
allocation tests split into six disjoint sets of ten cases. Each group
records counts and the tested binary's SHA-256 under
`mongodb-results/independent/group-N/checks.json`. The runner checks
all expected suite names and both server identities before producing
the combined report. Tests that depend on setup order and lifecycle
checks keep their existing execution paths. The shared Node drivers
run on their own pair of servers. This lets the driver decode `getLog`
strictly even when raw BSON tests leave non-UTF-8 field paths in
MongoDB's in-memory log. Both server identities must match the
Python comparisons.

For a long staged run, set `MAKO_MONGODB_INTEGRATION_RESUME=1` on the
initial run and on each retry. Completed groups can be reused when the
Git tree, server binaries, Python runtime, PyMongo version, suite order
and partition match. A failed group has no receipt. Other independent
groups continue, and any failure prevents a combined passing report.
Keep the default fresh run when validating reproducibility.

```sh
scripts/mongodb_container.sh --staged env MAKO_MONGODB_INTEGRATION_JOBS=4 bash scripts/test_mongodb.sh full
```

The storage adapter also has an in-memory test backend. `Store::in_memory()`
runs the same command, query, update, and index implementation with versioned
memory records. It is available to unit tests and to external test harnesses
that enable the `test-memory` Cargo feature. The server always opens real
STO/RocksDB storage.

```sh
# Transaction, scan, and snapshot contracts against both backends.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh focused backend_contract

# Captured command fixtures using only the in-memory backend.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh focused in_memory_matches_reference

# Replay aggregation cursor fixtures on both backends.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh focused aggregation_replay_tests
```

The memory backend enforces atomic writes, rollback, read-your-writes, point
and range conflicts, ordered scans, and retained snapshots. It has no durable
checkpoints or filesystem capacity; physical disk usage is zero. Keep restart,
crash, replication, and physical storage tests on the real backend. Tests opt in
explicitly, so existing storage tests continue to exercise STO/RocksDB.

The wrapper accepts `MAKO_CONTAINER_ENGINE`, `MAKO_DOCKER_IMAGE`,
`MAKO_MONGODB_TARGET_DIR`, and `MAKO_MONGODB_CARGO_HOME` overrides. For an existing
Podman build image:

```sh
MAKO_CONTAINER_ENGINE=podman MAKO_DOCKER_IMAGE=localhost/mako-build:merge \
  scripts/mongodb_container.sh
```

The wrapper builds the pinned PCRE2 10.40 source archive once in the target
directory, with MongoDB's 200,000 match limit and 4,000 depth limit. CMake and
a C compiler are required. The crate checks the PCRE2 version through
`pkg-config`; use the wrapper for Cargo commands so they find the pinned build.
The safe Rust `pcre2` wrapper handles compilation and matching. JIT is disabled.

The full suite checks formatting, Rust tests, Clippy, and Python/Node driver scenarios
against both Mako and MongoDB 8.0.38. Reference server and Node archives have
pinned SHA-256 digests in `tests/mongodb/reference.json`. Python dependencies
and Node dependencies are pinned separately. Downloads and generated data stay
in the configured target directory. Integration logs and the result record are
written below `mongodb-results` in that directory.

## Run the development server

Inside the container:

```sh
cargo run --manifest-path crates/Cargo.toml -p mako-mongodb -- \
  --dbpath /tmp/mako-mongodb-data --bind 127.0.0.1:27017
```

Use `mongodb://127.0.0.1:27017/?directConnection=true&retryWrites=false`.
The server requires an explicit data directory and defaults to a loopback
listener. It advertises MongoDB 8.0 wire version 25, standalone topology, and
the configured logical session timeout, which defaults to 30 minutes. PyMongo
and Node drivers can use implicit and explicit sessions. This negotiation does
not claim full API support.

### Test with access control

Add `--auth` to the server command. On a fresh database, connect over
loopback and create the first administrator in `admin` with a disposable
password. For example, use this command in a local `mongosh` session.

```javascript
db.getSiblingDB("admin").createUser({
  user: "localAdmin", pwd: passwordPrompt(), roles: ["root"]
})
```

Reconnect with `--username localAdmin --authenticationDatabase admin`
and enter the password at the prompt. The localhost exception ends when
the first user or role commits. To disable it, start with
`--setParameter enableLocalhostAuthBypass=false` after creating an account.
Keep `--auth` on subsequent starts. Authorization is a startup option.

Each operation reloads the account and grants. Checks cover ordinary
reads and writes, nested pipeline sources and outputs, role management,
metadata visibility, cursor and logical session ownership and selected
administrative actions. The listener denies unmapped commands and
ambiguous ordered fields when access control is enabled. Some checks
are stricter than MongoDB. The complete authorization audit and
deployment hardening are unfinished. Keep development servers on a
trusted network.

### Test with TLS

Run the server with an unencrypted PEM certificate chain and matching
private key in the same file, plus CA certificates for verifying clients.
Restrict access to the key file. A local example follows.

```sh
mako-mongodb --bind 127.0.0.1:27017 --dbpath /tmp/mako-mongodb --auth \
  --tlsMode requireTLS --tlsCertificateKeyFile server.pem --tlsCAFile ca.pem
```

By default this requires a trusted client certificate. A client can then
use SCRAM or authenticate against `$external` with `MONGODB-X509`. Create
the external account with the subject of the client certificate as its
username. The client-supplied name, when present, must match that subject.
For simple names, obtain the subject with
`openssl x509 -in client.pem -noout -subject -nameopt RFC2253` and omit
the `subject=` prefix. To permit clients without a certificate, add
`--tlsAllowConnectionsWithoutCertificates`. A presented certificate still
has to validate. TLS and access control are separate startup choices.

The listener supports TLS 1.2 and 1.3. `--tlsDisabledProtocols TLS1_2`
restricts it to TLS 1.3. `--tlsCRLFile` loads PEM revocation lists.
The mixed `allowTLS` and `preferTLS` modes also accept plaintext clients.
Use `setParameter` to advance from `allowTLS` to `preferTLS`, then to
`requireTLS`. Existing connections retain their transport. The corresponding
`sslMode` values use the `SSL` suffix. TLS is disabled by default.

System trust stores, encrypted keys, OCSP, cluster certificates, uncommon
subject encodings and the full protocol and reload error matrix remain open.
The `security` suite creates temporary keys and a CA with OpenSSL inside
the test container and exercises PyMongo and Node against both servers.

## Server-side JavaScript

The [MongoDB 8.0 scripting API](https://www.mongodb.com/docs/v8.0/core/server-side-javascript/)
is deprecated upstream. The adapter supports `$function` expressions and
`$where` predicates with string or BSON Code bodies. A function can receive
field paths, computed arrays and variables. A predicate sees the matching
document through `this` and `obj`. Each statement gets its own lazy QuickJS
context. A single statement using both features can fail with code 4649200.

`$accumulator` accepts `init`, `accumulate`, `merge` and optional `finalize`
functions. For groups with document keys, `initArgs` can refer to the key
fields. `accumulateArgs` is evaluated on each input row. Grouping can
spill partial state to disk and call `merge` before finalization.

[`mapReduce`](https://www.mongodb.com/docs/v8.0/reference/command/mapreduce/) and its alias `mapreduce`
accept string or Code functions, query, sort, limit, scope, and optional
finalization. Inline mode returns a single `results` array. Collection
output uses the aggregation engine for replacement, merging, or reducing
against existing values. Explicit `out.db` selects a destination database
and changes the response to include both names. Source filtering, sorting
and key grouping use the explicit locale or the source default. Output
updates use the destination's comparison rules. Authorization checks
read access on the source and write actions on the destination. Explain,
sharded output, large-group reduction boundaries and exact JavaScript
engine behavior remain open.

The interpreter runs in the server process with a 100 MiB heap limit, a
512 KiB script stack limit and a 60 second per-call deadline. It checks
operation interrupts and `maxTimeMS`. It exposes no filesystem, network,
module loader or database bindings. Scripts share the server's process boundary.
`--noscripting` rejects predicates during parsing and functions at evaluation.
The `security` suite checks both behaviors with a read-only account and
restarts the same database with scripting enabled.

QuickJS differs from MongoDB's interpreter. Stored functions in `system.js`,
some shell helpers, rare BSON values, scope continuity across cursor pages,
and exact syntax and stack diagnostics remain open.

## Implemented subset

- Partial ordered indexes with filtered builds, transactional membership changes,
  unique enforcement, TTL expiration, explicit hinted reads and automatic
  single sorted plans with cache reuse. Other automatic consumers and broader
  implication and planner combinations remain pending.

- Collection query validators with strict/moderate/off levels, error/warn actions,
  write bypass and durable catalog options. JSON Schema validation and query
  matching cover the captured keyword matrices described below. The full
  validation and query planning audits remain pending.

- MongoDB 8.0 `bulkWrite` across namespaces, including inserts, replacements,
  pipeline/modifier updates, deletes, upserts, command bindings and literal
  operation constants. The complete typed envelope is checked before writes;
  semantic errors follow ordered/unordered execution. Single writes share the
  atomic selector with `findAndModify`. Results include typed duplicate-key
  details, summaries and an immutable cursor that survives collection removal.
  Tests cover both document sequences, strict API, `errorsOnly`, unacknowledged
  replies, exact batch boundaries, the 30 MiB result cap and oversized error
  serialization after insert groups. Multi-writes accept natural, identifier
  and supported ordinary secondary hints, with eligible automatic index plans.
  Scan positions survive commits; indexed-key changes prevent repeated updates,
  and buffered trial records are refetched before use. Delete batches preserve
  prior commits and recheck rows after yielding. Namespace metadata options,
  general planning, full validation/error/resource audits, other
  collations, sessions, retryable writes, transactions, security and distributed
  execution remain unfinished.

- `findAndModify` and its lowercase alias for atomic update, replacement,
  pipeline update and deletion, with old/new images, projection, upsert,
  command bindings and supported array filters. Selection covers natural,
  identifier and ordinary secondary scans, indexed trials and sorted limits.
  Projection execution errors retain the committed write; a missing collection
  bypasses projection preparation. Unique-key errors carry typed key values.
  Strict Stable API 1 accepts the canonical command name. General planning,
  remaining options, other collations, complete error/resource behavior and
  replicated or transactional execution remain unfinished.

- Command-level `let` in update batches, with bindings available to pipeline
  updates and query expressions. Binding failures follow statement ordering
  and preserve the tested upsert collection-creation side effects. Variable
  diagnostics distinguish command bindings, projection stages and direct
  expressions. The remaining binding option/resource audit is still open.

- `distinct` over natural and identifier scans, explicit secondary hints and
  eligible automatic secondary indexes. Results use BSON ordering and numeric
  equality while preserving the first value's BSON representation. Covered
  index reads preserve missing/null/undefined and nested-array behavior.
  Null predicates that need document filtering use FETCH. Bounded fallback
  reads can use other fields' indexes, compare competing indexes and multikey
  bounds through cold trials, and combine eligible indexed OR branches.
  Dotted paths, numeric array positions, tested validation order, help, UUID
  resolution and both response-size checks match the reference matrices.
  `distinct` is excluded from Stable API 1, as in MongoDB 8.0. General competing
  plans, index skipping, yielding, complete deadlines, other collations and the
  remaining command audits are still open.

- Constant-false `$expr` match nodes retain their diagnostic form and evaluation
  order across `find`, `count`, `aggregate` and `distinct`. This preserves errors
  in earlier siblings; constant-true match expressions still simplify away.

- Byte-preserving planner errors for invalid and ambiguous index hints in
  `find`, `aggregate` and `count`. Covered diagnostics include normalized query
  trees, source sort/projection and cardinality options, collation, and the
  first two matching index descriptions. Abbreviated BSON strings preserve raw
  bytes even when truncation splits a UTF-8 sequence. Diagnostic text is built
  only after hint resolution fails. The complete normalization, validation-order
  and diagnostic resource audits remain open.

- `find`, `aggregate`, `count` and `distinct` accept explicit locale
  collations. The container builds and caches pinned ICU 57.1 alongside PCRE2.
  Cursor continuations retain the original collation, even on a different
  worker. A query with a different ordering from a hinted index can scan
  and filter the entries. Tests cover predicate equality, range filters,
  grouping, sorting, set membership, strict API reads and raw sort keys.
  Field names still compare bytewise. Writes in `update`, `delete`,
  `findAndModify` and `bulkWrite` use the individual statement's collation
  for selection and update expressions, including array filters, `$pullAll`
  and `$addToSet`. A replacement cannot change the spelling of an immutable
  identifier. Index membership and collection validators remain independent
  of a write's locale.
- Ordered, hashed and wildcard secondary indexes accept explicit collation
  definitions. They retain their comparison rules across reopen and
  `reIndex`. Partial membership, duplicate keys, wildcard path bounds,
  raw index metadata, and first and later catalog batches have reference
  coverage. A worker retains at most 16 recent ICU handles for reuse.
  Remaining planner choices, mixed locale diagnostics,
  large secondary keys and concurrency need further testing.
- A collection's default collation applies to its identifier tree, new
  secondary indexes and read and write operations. An explicit simple
  override uses binary comparison. An identifier scan can expose ICU key
  bytes through `returnKey` while a direct point lookup returns the original
  identifier. Tests cover ordered BSON, uniqueness, rebuilds, capped copies
  and durable reopen with matching key prefixes longer than 8 KiB.
- `create.idIndex` accepts the canonical identifier key, validates index
  options and normalizes the index name to `_id_`. Binary collections can
  request version 1. An interrupted rebuild leaves that version intact.
  A successful rebuild or capped copy produces version 2.
- Views default to binary comparison, independently of the physical
  collection. Creating or modifying a view checks the collations of both
  dependencies and dependents. `find`, `count`, `distinct` and `aggregate`
  enforce the view's ordering. Joins and union branches keep the outer
  locale while checking the foreign index's physical key encoding. A
  foreign view's stages run before the equality predicate in `$lookup`.
  These checks include nested views and empty inputs from `$documents`.
  Changes during a running cursor and more complex nested plans need
  further validation.
- BSON framing for `OP_MSG` and initial `OP_QUERY` handshakes, document sequences,
  checksum validation and checksummed replies, message limits, and the default 200-level BSON wire
  depth limit. Empty containers count toward that limit; JavaScript code with
  scope adds two levels. Overflow is rejected before owned decoding and returns
  a command error without closing the connection, including legacy handshakes.
  Storage applies its separate 180-level limit to nonempty objects and arrays.
- `hello`, `isMaster`, `ping`, and the tested Stable API validation cases.
- `applyOps` accepts standalone insert, update, delete and no-op entries,
  selected collection and index commands, and nested batches. Inserts
  can replace documents with the same identifier. Updates accept legacy
  modifiers, replacements and version 2 document and array diffs. The
  command checks the batch shape and privileges before starting. Each
  data entry has its own transaction, so earlier writes can survive an
  error. UUIDs guard writes against a dropped and recreated collection.
  Create and drop can restore catalog entries by UUID. Direct system
  collection writes, binary deltas, replicated transaction replay and
  some metadata and DDL modes are unsupported. Each diff can add at
  most one million array slots across its nested changes.
- `listCommands` reports the implemented command catalog with reference-compatible
  descriptors and an optional test-command entry. Listed commands still have the
  option and semantic gaps recorded in the compatibility inventory.
- `serverStatus` reports listener traffic, connections, operations, document
  and cursor counters, sessions and catalog totals. It identifies the actual
  engine. `top` tracks activity for up to 8,192 namespaces per listener.
  Lock attribution and timings are approximate. Section selection, nested
  metric exclusions and per-operation accounting are partial. `hostInfo`
  reads available Linux system and cgroup data and omits mount details.
- `profile` configures per-database levels and filters plus server-wide
  `slowms` and `sampleRate`. Selected data operations write to a capped
  `system.profile` collection. The default capacity is 1 MiB. Runtime
  settings reset on restart and saved history persists. Sampled commands
  can contain application data. Enable profiling only in trusted environments.
  History skips writes during backup locks. Detailed execution metrics,
  slow log integration and complete filter behavior remain open.
- `shutdown` on the unauthenticated listener requires a loopback peer and
  the admin database. Success closes the connection. The server interrupts
  active work, releases backup locks and joins its workers. Replica stepdown
  and quiescence do not apply to the standalone.
- `connPoolStats` describes the empty outbound pool. `dropConnections`
  validates remote addresses without disconnecting incoming clients.
  `getLog` reports up to 1,024 recent listener events or startup warnings.
  `logRotate` flushes the inherited stream and records the rotation request.
  `rotateCertificates` reloads the PEM files for future connections. A failed
  reload leaves the active configuration in place. Existing connections
  keep their session. With TLS disabled the command succeeds without a reload.
- `getClusterParameter` and `setClusterParameter` support the ten parameters
  advertised by a MongoDB 8.0.38 Community standalone. Settings survive
  restart in `config.clusterParameters`. Reads normalize values to their
  declared BSON types. Effects on authenticated read timeouts, sampling,
  sharding, change streams and encrypted collections remain incomplete.
- The default standalone reports sharding disabled and validates requests
  for replica-set configuration, oplog management, cluster defaults and shard
  operations. It returns MongoDB's standalone errors where these require a
  configured deployment. No replica-set or shard state is changed. The
  `router_commands` suite also checks 38 commands absent on a MongoDB 8.0
  Community standalone. Router and edition-specific execution remain pending.
- `validate` scans a committed collection snapshot. It checks BSON, collection
  validators, index order, key counts, record references and multikey metadata.
  Use `metadata: true` to check catalog and index headers without reading data.
  Full validation also counts physical index nodes and entries. Mako has no
  separate fast count. A healthy collection returns `repaired: false` even
  with `repair: true`. Repair of damaged collections returns an error and
  leaves records untouched. Corruption details and BSON checks are partial.
- `validateDBMetadata` checks a catalog snapshot for Stable API v1 compatibility.
  Use `apiParameters: {version: "1", strict: true, deprecationErrors: true}`
  and optionally select `db` and `collection`. Sparse indexes appear in
  `apiVersionErrors`. A view with a disallowed stage such as `$fill` can fail
  the command itself. The command is outside strict Stable API v1.
- `getCmdLineOpts` on the `admin` database reports the standalone server's
  arguments and explicit network, storage and server settings. A requested
  port of zero stays zero in this reply. Embedded engines report empty
  settings. With `--auth`, the caller needs the cluster `getCmdLineOpts`
  action to inspect these settings, including the data directory.
- `getParameter` on `admin` exposes `allowDiskUseByDefault`, the read-only
  `featureCompatibilityVersion` and the five
  startup settings `enableTestCommands`, `disableLogicalSessionCacheRefresh`,
  `localLogicalSessionTimeoutMinutes`, `logicalSessionRefreshMillis` and
  `maxSessions`. It also reports `tlsMode` and its alias `sslMode`.
  The authentication settings are `authenticationMechanisms`,
  `enableLocalhostAuthBypass`, `scramIterationCount` and
  `scramSHA256IterationCount`. The wildcard and `allParameters` list
  the 13 supported settings.
  Use `showDetails` to inspect their mutability.
- `setFeatureCompatibilityVersion` accepts a confirmed 8.0 request.
  Mako remains at 8.0. A confirmed 7.0 downgrade returns
  `CommandNotSupported`. `compactStructuredEncryptionData` checks request
  syntax, missing namespaces, views and unencrypted collections. Queryable
  Encryption storage and compaction remain unavailable.
- `setParameter` changes `allowDiskUseByDefault` for subsequent queries on
  the same engine. It returns the previous value in `was`. Explicit
  `allowDiskUse` on `find` or `aggregate` takes precedence. To start with
  spilling disabled, pass `--setParameter allowDiskUseByDefault=false`.
  Runtime changes are lost on restart. With `--auth`, changing this setting
  requires the cluster `setParameter` action.
- `killAllSessions` can select users by name and authentication database.
  `killAllSessionsByPattern` accepts a user digest or full session ID.
  An empty list targets all sessions. Matching operations are interrupted
  and their cursors close. Session IDs remain reusable. With `--auth`,
  these commands require the cluster `killAnySession` action.
- `db.aggregate([{$listClusterCatalog: {}}])` returns active collections and
  views with their namespace, database, type, options, catalog information and
  applicable identifier index. Run it on `admin` to include all Mako databases.
  The first nonzero batch opens an immutable catalog snapshot. A standalone
  collection reports `sharded: false`. Setting `tracked` and `shards` to true
  adds `tracked: false` and an empty shard list. Balancing fields apply only to
  sharded collections. Use an explicit sort when order matters.
- A standalone server rejects `watch()` on a client, database or collection.
  It checks change stream options, resume token types, view restrictions
  and read concern before returning the deployment error. It does not
  produce change events. `$changeStreamSplitLargeEvent` requires a change
  stream, and `$shardedDataDistribution` requires a router.
- Search, vector search and search-index management return the reference
  errors for an unconfigured search service. The server still supports
  regular Mako indexes. `$rankFusion` reports the default feature restriction.
- `$querySettings` on a database and `$queryStats` on `admin` start a
  collectionless pipeline. Both produce empty input on this standalone
  server. Settings require replication, and the reference's default query
  sampling rate is zero. Downstream stages such as `$facet` still run.
  `setQuerySettings`, `removeQuerySettings`, `configureQueryAnalyzer`
  and `$listSampledQueries` return the standalone deployment errors after
  validation. Enabling sampling and applying replicated settings remain open.
- Use `db.aggregate([{$listLocalSessions: {}}])` for recent activity. The
  cursor captures session IDs when it opens and reads the current `lastUse`
  as it returns each row. A cache flush can remove a pending row. For
  persisted activity, start an aggregation on `config.system.sessions`
  with `$listSessions`. Both stages accept `users` or `allUsers: true`.
  With authorization enabled, listing all users' sessions requires the
  cluster `listSessions` action.
- `buildInfo` and its `buildinfo` alias report this adapter's build, compiler,
  architecture and STO/RocksDB engine. `version` is `8.0.0-mako-<adapter version>`;
  `versionArray` denotes the MongoDB compatibility target. The native adapter
  version is also in `buildEnvironment.makoVersion`. Git revisions include a
  dirty marker for uncommitted builds, or `unknown` for source exports without
  Git metadata. Release packagers can supply `MAKO_MONGODB_SOURCE_REVISION`.
  The response identifies QuickJS as the JavaScript engine. `buildEnvironment.tlsLibrary`
  identifies rustls. The OpenSSL version document is empty.
- Role administration supports create, update, drop, grant, revoke and
  `rolesInfo`. Built-in privileges are derived from the 8.0.38 reference.
  The private role catalog supports transactional inheritance checks and
  reference cleanup. It is separate from ordinary collection documents.
  The listener uses these grants for access checks when `--auth` is enabled.
- User administration supports create, update, drop, role grants and
  revocations, mechanism selection and `usersInfo`. A private catalog stores
  UUIDs and salted SCRAM verifiers. Dropping a role removes its references
  from users in the same transaction. Without `--auth`, any client can
  change users or request verifiers via `showCredentials`.
  Use disposable credentials and keep this endpoint on a trusted network.
- `hello` and its aliases negotiate `saslSupportedMechs` and speculative
  SCRAM. Clients can authenticate over `saslStart` and `saslContinue` with
  SCRAM-SHA-256 or SCRAM-SHA-1. The server bounds individual SCRAM
  payloads at 64 KiB. It supports the optional final empty exchange,
  client and server address restrictions, and database-scoped `logout`.
  A successful `authenticate` with `MONGODB-X509` uses a verified TLS client
  identity. Both explicit and speculative X.509 authentication are supported.
- Restrict login mechanisms at startup with, for example,
  `--setParameter authenticationMechanisms=SCRAM-SHA-256,MONGODB-X509`.
  The allowed list also limits the verifiers generated for new passwords.
  SCRAM iteration settings accept integer counts of at least 5,000 at
  startup or runtime. The defaults are 10,000 for SHA-1 and 15,000 for
  SHA-256. Existing credentials retain their counts across changes and
  restarts. `serverStatus.security.authentication` reports negotiation
  requests, login attempts and successes, including speculative attempts.
- `connectionStatus` reports the authenticated user, inherited roles and
  requested privileges. It checks the current user UUID and origin restrictions
  to catch deleted or replaced accounts. Both diagnostic commands support
  help and generic/session validation. They reject strict Stable API 1 and
  transaction metadata. Build-info requests reject document sequences.
  Connection-status requests ignore them. Complete metadata and resource
  audits remain unfinished.
- [Clustered collections](https://www.mongodb.com/docs/v8.0/core/clustered-collections/)
  accept `clusteredIndex: { key: { _id: 1 }, unique: true }` and an
  optional index name. Natural scans use the collection's ordered
  identifier, including collation and identifiers over Mako's inline
  key limit. The same order breaks secondary index ties. Collection
  expiration uses date identifiers and can be changed with `collMod`.
  MongoDB's cluster key appears in `listIndexes`. DDL, validation and
  statistics distinguish it from separate secondary indexes. Mako
  maintains a local identifier tree for lookup and cursor continuation.
  Clustered record storage uses catalog version 6. The existing layouts
  for ordinary, capped and legacy collections remain readable.
- `explain` on a clustered `find` reports identifier point lookups,
  clustered ranges, scan direction, residual predicates and blocking
  sorts. Execution statistics count the records visited by the scan,
  including a record that ends a bounded scan. Competing plans, cache
  diagnostics and the complete set of execution counters remain partial.
- `explain` accepts `count` and `distinct` at all three verbosity levels.
  Count plans report fast counts, indexed ranges, documents examined,
  skips and limits. Eligible distinct scans seek past duplicate key
  prefixes. A covered plan reports visited index entries before the
  distinct set is assembled. With two eligible point scans, the planner
  can also intersect the streams by record ID (`AND_SORTED`). The winning
  plan continues from its buffered results. Explaining the command leaves
  index access counters unchanged. Specialized indexes, views, broader plan competition,
  cache details and exact work counters still need testing.
  Run `bash scripts/test_mongodb.sh compare explain_count_cases explain_distinct_cases explain_trials_cases node_explain_reads`
  in the test container to compare these paths with MongoDB 8.0.
- `explain` accepts a single `update` or `delete` statement and
  `findAndModify`. Execution simulates the requested change in memory
  and reports matches, modifications, deletes and upserts. It leaves
  data and index access counters unchanged. Sorted single writes can
  select an index in reverse order and compare two competing scans.
  Broader plan competition, views, specialized indexes, cache state
  and exact work counters still need testing.
  Run `bash scripts/test_mongodb.sh compare explain_writes_cases explain_write_sorts_cases explain_write_options_cases write_selection_cases node_explain_writes`
  in the test container to compare dry runs and actual writes.
- `aggregate` can return a plan with `explain: true` or run inside
  `explain` at any of its three verbosity levels. Strict Stable API
  clients should use the outer command. Plans show eligible pipeline
  optimizations, including index order, covered projections, blocking
  sorts, skips and limits. For two competing scans, the winner can
  continue past the 101-result trial. Remaining supported stages
  follow a `$cursor` entry. Opening that entry increments the selected
  index's access counter even for planning alone. Explaining `$out`
  or `$merge` does not publish any writes. Grouping, joins, special
  sources, views, resource statistics and failure cases remain partial.
  Run `bash scripts/test_mongodb.sh compare explain_aggregate_cases explain_aggregate_sorts_cases explain_aggregate_stages_cases explain_aggregate_options_cases node_explain_aggregate`
  inside the test container to exercise these paths.
- Eligible `$group` stages in an aggregation plan use explain version 2.
  These plans show the input scan, projections and grouping steps.
  An indexed count can use `COUNT_SCAN`. Classic plans show accumulator
  expressions and their memory estimates, the group output count and
  spill statistics. The local slot numbers, instructions and storage
  sizes can differ from MongoDB's. Further work includes more optimizer
  rules and exact resource accounting.
  Run `bash scripts/test_mongodb.sh compare explain_groups_cases explain_group_stages_cases node_explain_aggregate`
  in the test container to exercise this behavior.
- For a scalar grouping key, a suitable index can return one entry per
  group. This applies to key-only groups and groups that use only
  `$first` or only `$last`. The index can have a fixed equality prefix.
  Explain reports the scan direction and the resulting
  `$groupByDistinctScan` projection. Several equality prefixes can
  require a merge of sorted index streams followed by ordinary grouping.
  Additional multikey, partial, sparse and collated plans need testing.
  Run `bash scripts/test_mongodb.sh compare group_distinct_cases explain_group_distinct_cases node_explain_aggregate`
  in the test container to check both execution and plans.
- Plans for `find` and `aggregate` on a view show the expanded pipeline,
  source collection and effective collation. Two bounded indexes can
  compete with a record ID intersection, including a point scan on
  `_id`. A database aggregation using `$documents` shows its internal
  queue, projection, unwind and root replacement. Plans for statistics,
  session and catalog sources report the rows consumed by later stages.
  Additional source options, larger trials, exact batching and concurrent
  catalog changes still need verification.
  Equality on a numeric `_id` can still use an ordinary index across
  collations. The optimized plan depends on the command and on the
  projection, sort and collection type.
  Run `bash scripts/test_mongodb.sh compare explain_documents_cases explain_sources_cases explain_views_cases explain_aggregate_pairs_cases explain_point_collations_cases node_explain_aggregate`
  to compare with MongoDB 8.0.
- The internal `$listCatalog` aggregation stage in the reference server
  supplies storage metadata for one namespace or a global scan from
  `admin`. Mako uses its own storage identifiers. This is separate
  from `$listClusterCatalog`. Engine-specific fields and concurrent
  catalog changes still need testing.
- Time-series creation commits the clustered `system.buckets` collection,
  generated schema, default metadata and time index when applicable,
  and `system.views` entry together. `collMod` changes the granularity,
  paired custom intervals or expiry. Logical and physical listings,
  index statistics, validation, compaction and drop use the same
  durable collection. Stored WiredTiger option strings have no effect
  on Mako's storage engine. Concurrent catalog changes need further work.
  Run `bash scripts/test_mongodb.sh compare timeseries_catalog_cases timeseries_changes_cases timeseries_diagnostics_cases node_timeseries`.
- Time-series inserts use the physical transaction and index paths.
  Measurements can omit or reuse `_id`. A cursor streams legacy buckets
  and compressed BSON Columns across batches. Local tests cover
  concurrent appends, aborted writes, reopen and expiration. The live
  interoperability test exchanges buckets in both directions with
  MongoDB 8.0. Additional index patterns, bucket filtering, large
  measurement rollover and bucket eviction need more comparison.
  Run `bash scripts/test_mongodb.sh compare timeseries_measurements_cases timeseries_unpack_cases timeseries_reads_cases timeseries_interop_cases node_timeseries`.
- For time-series `find` and `aggregate`, `explain` shows the expanded bucket
  command, physical scan, residual unpack filter and execution counters.
  A metadata predicate can select whole buckets. A time predicate can
  narrow a clustered scan using the rounded bucket start. The catalog
  remembers extended dates across deletion and restart. Older catalogs
  without this flag use the conservative scan. These plan checks cover
  single-node reads, including overlapping intervals and index trials.
  Run `bash scripts/test_mongodb.sh compare explain_timeseries_cases node_timeseries`.
- Time-series secondary indexes translate metadata paths and ordered
  extrema to keys on physical buckets. Creation, listing, grouped
  failures, visibility, hints, partial filters, partial TTL and removal
  have live driver checks. Metadata and measurement filters can select
  candidate buckets before the original match runs on unpacked rows.
  Unordered appends retain successful buckets when an indexed path
  contains an array. Additional geometry, filtering, planning and
  concurrent build behavior need comparison.
  Run `bash scripts/test_mongodb.sh compare timeseries_indexes_cases timeseries_index_changes_cases timeseries_index_builds_cases timeseries_partial_indexes_cases node_timeseries`.
- Time-series updates accept multi-document modifiers on metadata.
  Counts refer to the measurements in each affected bucket. Deletes can
  remove a bucket or rebuild it with surviving rows. A single removal
  through `findAndModify` returns the selected measurement. The durable
  contention test runs two update workers and two delete workers on one
  bucket and verifies the remaining rows and indexes after restart.
  Mixed bulk writes include cursor continuations. More projection
  and concurrent catalog cases need comparison.
  Run `bash scripts/test_mongodb.sh compare timeseries_updates_cases timeseries_deletes_cases timeseries_bulk_cases node_timeseries`.
- A time-series `2dsphere` index on a measurement stores an S2 covering
  per bucket. `$geoWithin` and `$geoIntersects` select candidates before
  checking individual points. `$geoNear` on a measurement computes
  distances after unpacking and sorts the matches. A metadata location
  can use a proximity cursor before unpacking. Bucket IDs respect input
  order across metadata groups when a schema change opens a new bucket.
  Counts without event filters sum the version 2 and 3 bucket counts
  and use the time column for version 1. More combinations of indexes,
  regions, multikey filters, count expressions and explain need testing.
  Run `bash scripts/test_mongodb.sh compare timeseries_geo_indexes_cases timeseries_geo_near_cases timeseries_geo_reads_cases timeseries_counts_cases node_timeseries`.
- `create` accepts `capped: true`, a byte limit in `size` and an optional
  document limit in `max`. Natural scans use insertion order. Each insert
  trims older documents and their index entries in the same transaction.
  The newest document can exceed the limit. Updates and changes through
  `collMod` (`cappedSize` or `cappedMax`) defer trimming until insertion.
  `collStats` reports the limits. `$out` rejects capped destinations.
  `cloneCollectionAsCapped` and `convertToCapped` copy documents into a
  staged collection with an identifier index. Publication is atomic.
  Clones with `temp: true` expire on reopen. Copying holds the catalog
  gate and can delay unrelated writes. Older rows without generation
  metadata may lose their original insertion order.
  Copying a clustered source retains its key and expiry. MongoDB 8.0.38
  can skip a prefix while copying and subsequently retain inserts beyond
  those capped limits. Mako follows that behavior for clustered copies.
- [Tailable cursors](https://www.mongodb.com/docs/v8.0/core/tailable-cursors/) scan capped collections
  in natural order. A nonempty source stays open at EOF even when no rows
  match. `awaitData` releases the read snapshot before waiting for a
  committed insert. `getMore.maxTimeMS` bounds that call's wait, with
  a one-second default. A lost scan position returns `CappedPositionLost`.
  The server checks session, cursor and operation cancellation while waiting.
  A capped clustered cursor requires majority read concern. It resumes
  from a binary position and checks that the position still exists.
  Record numbers on older or converted collections, oplog-specific behavior
  and some metadata projections remain open.
- Basic `create` and ordered/unordered `insert` operations with durable writes
  and `_id` uniqueness. Int32, Int64, Double, and Decimal128 identifiers use
  exact numeric equality while the stored document retains its original BSON
  type. Exact 16 MiB documents pass storage, restart, and driver tests,
  including documents whose identifier occupies almost the entire document.
  Insert size validation precedes generation of a missing `_id`, so an accepted
  record may grow by 17 bytes. Scans, indexed reads, cursor batches and sort/merge
  spill storage retain these records. No-op and fixed-width in-place updates
  preserve them; rebuilding an oversized result returns the reference size error.
- Object and JavaScript identifiers with scope, nested arrays, and DBRef field
  validation. Object field order participates in equality; nested numeric values
  use the same exact comparison as top-level identifiers.
  Identifier validation and canonical keys accept nesting through the wire
  boundary. Index scans enforce their own BSON reconstruction depth; a value
  containing 100 nested JavaScript scopes can be stored and read naturally,
  while an `_id` index scan returns overflow. A duplicate of that value returns
  `DuplicateKey`; MongoDB 8.0.38 crashes while constructing that error. That
  reference defect is recorded in the compatibility inventory.
- `find` with field equality, comparison and membership predicates, logical
  operators, `$exists`, `$size`, `$all`, `$elemMatch`, `$type`, `$mod` and the four
  bitwise predicates. Regex matching accepts BSON regex values, `$regex` and
  `$options`, including patterns in `$in`, `$nin`, `$all` and `$not`.
  Matching covers dotted
  paths, array elements, explicit array positions, null and missing fields.
  Cursors enforce document and byte batch limits, query limits, `getMore`,
  and `killCursors`. Eligible `_id` equality keeps its direct lookup shortcut.
  Null, array, Symbol and DBPointer predicates use ordinary plan exhaustion and
  sort validation, even when a stored identifier can match at most one document.
- `$geoWithin` (including the legacy `$within` spelling) accepts boxes,
  polygons and circles in Cartesian coordinates, spherical caps in radians
  and GeoJSON regions. `$geoIntersects` uses spherical geometry. The shared
  matcher handles ordinary BSON and pipeline rows, holes, antimeridian
  crossings, strict winding order and multi-geometries. An array of
  locations matches if any element qualifies. A GeoJSON MultiPoint must
  have every point inside a region to satisfy containment.
  These predicates also work in partial filters on ordinary indexes.
  Degenerate shapes and numerical boundary behavior still need more tests.
- `2d` stores interleaved grid coordinates, with configurable `bits`, `min`
  and `max`. `2dsphere` stores S2 keys for legacy points and GeoJSON with
  index versions 1, 2 and 3. Ordinary and compound definitions share the
  secondary tree's build, unique enforcement and transactional key updates.
  `find` can select a geographic index for a positive field predicate or
  use an explicit hint. It checks each candidate against the original
  geometry. The older spherical versions scan the index without narrowing
  the range. More work remains on competing plans, exact range selection,
  explain output and key limits for large shapes and arrays.
- Native `text` indexes maintain weighted terms and per-document scores on
  inserts, updates, deletes and builds. They support scalar prefix and suffix
  fields, dotted paths, arrays, partial filters, language overrides and
  the `{"$**":"text"}` pattern. The index stores one key per distinct term.
  See [the language data notes](src/text_search/NOTICE.md) for the scope
  of the stop word lists and Unicode tables. Legacy language processing,
  key limits and concurrent builds need more testing.
- `$text` searches terms, quoted phrases and exclusions using the collection's
  text index. Supply equality predicates for each field before the text fields
  in a compound index. For an aggregation, use `$text` in the first `$match`.
  To rank results, sort on `{rank: {$meta: "textScore"}, _id: 1}` and include
  `rank: {$meta: "textScore"}` in the projection. Text queries also work with
  count, distinct, and write selectors. MongoDB Stable API v1 strict mode
  excludes text indexes. Use `explain` with `executionStats` to inspect per-term
  index reads, text rejections, and the effect of suffix filters. Alternate
  plans, work counters, metadata propagation and concurrent writes still need
  coverage.
- `$near`, `$nearSphere` and the `$geoNear` pipeline source use geographic
  indexes to return documents in closest-first order. Legacy coordinates
  use planar distances or spherical radians. GeoJSON points use meters.
  Aggregation supports distance bounds, query filters, multipliers, nested
  output paths, `includeLocs` and correlated lookup variables. Projections
  can read the original location and unscaled distance with `$meta`.
  `count` and `distinct` avoid buffering ordered documents. Writes recheck
  record identities across transaction boundaries. Distance ties, compound
  plans, numerical edges and cursor behavior during writes need further audit.
- `count` and driver `estimatedDocumentCount` support collection names and UUIDs,
  numeric skip/limit conversions, simple collation, standalone local/available/
  majority reads and explicit ordinary index hints. Exact single-interval counts
  compare encoded keys without BSON key decoding; multikey entries count each
  document once. Filtered scans preserve predicate failures, and eligible cold
  trials run before the command's skip and limit. Unfiltered counts traverse
  index nodes without fetching documents. Positive `maxTimeMS` deadlines cover
  scan and expression execution. Automatic secondary planning and remaining
  count options are still pending. Driver `countDocuments`
  uses the general aggregation `$group` implementation, including supported
  predicates, hints, skip and limit.
- Ascending and descending sorts use exact BSON comparisons, compound keys,
  shared-array correlation and numeric array positions. `skip` counts matching
  rows before projection; query limits apply after sorting and skipping.
  Large sorts use anonymous temporary runs. `allowDiskUse: false` enforces a
  memory budget, while small limits retain only the best candidates.
  In-memory find and aggregation sorts share the same tie handling for
  bounded heaps and full runs. Specify a unique final key for stable ordering.
- `find` with `returnKey` returns the selected index entry, or an empty
  document for a collection scan. Hinted identifier, ordinary, sparse,
  partial, hashed and wildcard scans have comparison coverage, including
  multikey selection, reverse traversal, pagination and blocking sorts.
  `$meta: "indexKey"` projects the chosen entry and is missing on a
  collection scan. `$meta: "sortKey"` needs a field sort and returns an array.
  Direct sort-key metadata survives `returnKey`, including dotted paths.
  Tests cover nested expressions, strict API rejection of index metadata,
  and spill with multikey values. Other plan choices and combinations of
  metadata still need coverage.
- `$natural` sorts and hints scan forward or backward through Mako's physical
  document keys. Pagination uses an exclusive continuation in the requested
  direction. Natural hints force a scan, and an additional field sort still
  controls the final result order.
- `showRecordId` and `$meta: "recordId"` expose signed 64-bit record numbers
  on new ordinary collections and binary keys on clustered collections.
  Find keeps the identifier separate from the source document during
  filtering, sorting, spill and
  candidate trials. Legacy ordinary collections lack insertion addresses
  and omit that metadata. Failed insert groups retain their local record
  number reservations. Mixed bulk writes and interrupted operations can
  still leave different gaps.
- Some sorted finds can use one index to select rows or another to supply
  order. Mako runs both plans, retaining results from the winner and caching
  the choice by the participating index identities and multikey paths.
  Tested choices include the identifier tree and multiple range assignments
  for an array. More complex trials and their explain output remain partial.
- Aggregation can project `recordId` while a source record is available.
  A computed projection after a sort, skip or limit generally runs later
  and omits the number. The selected index entry and sort tuple can survive
  field projection, unwinding, batches and disk spills. Comparisons cover
  plain scans, explicit hints, competing indexes, grouping and strict API
  errors. More nested pipelines and specialized sources need coverage.
- Projections include or exclude fields, traverse nested objects and arrays,
  and support positional `$`, find `$slice` and `$elemMatch`. Positional
  projection records the matching array offset and preserves it across sorted
  and paginated reads. Computed fields support field references, literals,
  arrays, object expressions, expression `$slice`, `$and`, `$or`, `$not`, `$cond`,
  `$ifNull` and `$switch`. Conditional results preserve missing values and BSON
  types. Find optimization follows the tested constant-folding order; update
  pipelines retain lazy branch evaluation. Boolean coercion and expression
  `$slice` can consume large shared intermediates before checking result size.
  `$eq`, `$ne`, `$gt`, `$gte`, `$lt`, `$lte` and `$cmp` compare shared values
  with exact numeric equality and BSON type ordering, including missing values.
  `$type`, `$isNumber` and `$isArray` inspect values without expanding shared
  containers. Type names distinguish missing, null and deprecated BSON types.
  `$arrayElemAt`, `$first`, `$last`, `$size` and `$in` support array access,
  counting and literal membership. Access preserves BSON element types and
  distinguishes an absent result from null. Indices require exact Int32 values;
  integral Double, Int64 and Decimal128 inputs are accepted within that range.
  Membership uses BSON equality, including nested values and literal regexes.
  `$$ROOT`, `$$CURRENT` and `$$REMOVE` have their tested projection behavior.
  Output preserves the tested field order as well as BSON value types.
- `$abs`, `$ceil` and `$floor` preserve numeric widths, signed zeros and the
  tested NaN encodings. Absolute value retains Decimal128 encoding bits except
  the sign. Decimal ceiling and floor quantize to exponent zero, producing NaN
  when that result cannot fit. Group execution preserves distinct type and
  integer-absolute-overflow errors. Large shared arrays and objects are validated
  without serializing them as numeric operands.
- `$sqrt` returns Double for integer/double inputs and Decimal128 for decimals.
  Decimal square roots preserve exact-result exponents and round in decimal
  precision without converting through binary floating point. Signed zeros,
  NaN signs/payloads and distinct classic/native domain errors follow the
  reference. Tests cover exponent extremes, values beside perfect squares,
  nested null bindings, group initialization, legacy BSON, cursors and atomic
  writes. Complete error payloads and the wider semantic/resource audit remain open.
- `$convert` and the nine `$toBool`, `$toInt`, `$toLong`, `$toDouble`,
  `$toDecimal`, `$toString`, `$toDate`, `$toObjectId` and `$toUUID` aliases support
  the tested BSON conversion matrix. Another 1,484 replay cases check conversion
  pairs and diagnostics, including source and target type names, overflow and
  binary formats. For example, `$toDate` accepts an Int64 millisecond count and
  rejects an Int32. Target, input and format validation retain their order.
  `onError` catches conversion failures and `onNull` handles nullish
  inputs lazily. Numeric parsing preserves range checks, decimal truncation and
  signed special values. Binary formats include Base64, Base64URL, hex, UTF-8
  and UUID, including legacy binary payloads and reference byte validation.
  Date parsing covers common calendar formats, weekday adjustments, offsets and
  timezone abbreviations. Tests retain 17,954 BSON/error fixtures and 170 new
  canonical forms. Binary-to-string conversion enforces the classic string limit
  before a parent expression can inspect the result. Its failures remain catchable
  by `onError`; an oversized uncaught diagnostic fails when the BSON error reply
  is built. Aggregate optimization, execution and cursor continuation retain their
  distinct error contexts. The resource increment passed 56,150 Python comparisons,
  174 library tests, 22 native integration tests and 44 Node scenarios. Remaining chained
  and relative date grammar, full error payloads and the broader resource and
  cross-command audit are recorded in the inventory.
- Write replies preserve the first two error messages and truncate later messages
  only when each exceeds 1 MiB. Nested error BSON and complete wire replies have
  separate size limits. Oversized diagnostics return code 10334 after the batch
  executes, so later unordered writes still persist and the connection stays
  usable. Failed pipeline statements roll back their own changes. Query optimizer
  errors retain one context prefix per predicate node, including explicit logical
  operators. Tests cover exact byte boundaries, partial writes, high-level driver
  errors and unacknowledged ordering. Other diagnostic and protocol cases remain
  under audit.
- Find and aggregation distinguish execution errors from plan preparation errors.
  Initial find errors include the namespace; continuations use the `getMore`
  context. Cold plan selection adds its own prefix, while active cached-plan
  failures retain their original messages. Computed filters participate in hinted
  multikey plan trials and can fail before an empty initial batch. The byte codec
  permits the cursor reply envelope around documents at the nesting limit.
  Find and aggregation automatically select a single eligible ordinary, sparse
  or partial index for the captured sorted plans, including equality prefixes and
  merged suffix ranges. Unsorted reads can select one bounded secondary index.
  Ordinary, sparse and partial indexes can compare captured sorted and unsorted
  multikey alternatives and reuse the winning plan. Bounded reads can sort after
  scanning, and ordinary indexes can also try an ordered whole-index scan.
  Two-point self-intersection remains pending.
  Cursors retain index identity and the multikey state established at planning.
  Sparse bounds distinguish missing fields, nulls, negation and value/object
  `$elemMatch` scopes. Compatible leading predicates permit sparse sorted scans;
  other predicates remain on FETCH. Strict Stable API reads exclude sparse
  indexes from automatic selection and hint resolution, including count. As in
  the tested MongoDB 8.0.38 server, strict mode still accepts ordinary sparse and
  background index creation options. Competing access paths and plan caching
  remain incomplete;
  a separate 288-case test retains those remaining planner differences.
- `$subtract` and `$divide` preserve numeric promotion and Decimal128 precision.
  Subtraction accepts a date followed by a number or date. Date differences,
  zero divisors, operand error order and leading-null simplification retain the
  tested distinctions between classic and newer group execution. Decimal
  division shares its quotient rounding with `$avg`, including subnormals and
  preferred exponents. Both operators work in projections, queries, update
  pipelines, group keys and accumulators, command variables and field rewrites.
- `$binarySize` measures string bytes and binary values, including the legacy
  binary subtype's inner length. `$bsonSize` measures objects with the reference's
  output-size and nesting checks. `$tsSecond` and `$tsIncrement` return unsigned
  timestamp components as BSON Int64 values. Nullish inputs produce null.
  Expression literals validate restricted binary subtypes recursively.
- `$concat`, `$split`, `$strcasecmp`, `$toLower` and `$toUpper` support the
  tested read, write, group and variable contexts. Case conversion changes ASCII
  letters and preserves embedded NULs and non-ASCII bytes. BSON text coercion
  preserves the tested numeric, date, timestamp and legacy Symbol/Code formats,
  including differences between classic and native grouping. Concatenation
  retains executor-specific null handling, operand order and constant folding.
  String allocation and buffer checks also apply when native group results
  enter classic pipeline stages, including fields those stages discard.
- `$strLenBytes` and `$strLenCP` distinguish UTF-8 bytes from code points.
  `$substrBytes`, its `$substr` alias, and `$substrCP` preserve the tested
  numeric conversions and reject byte ranges that split a code point.
  `$indexOfBytes` and `$indexOfCP` retain their different range and empty-match
  semantics. Tests cover native argument pruning, accumulator initializers,
  canonical forms, legacy BSON, scopes, atomic updates and cursor variables.
  Captured malformed-string cases preserve byte counts, boundary checks and
  executor-specific validation order. For a truncated final sequence, some
  `$substrCP` start positions abort MongoDB 8.0.38; Mako returns error 8 and
  retains the connection. These are tracked separately from passing comparisons.
- `$trim`, `$ltrim` and `$rtrim` remove the reference's default whitespace or a
  custom set of Unicode code points, including embedded NULs. They enforce the
  4,096-byte character-set limit and retain classic/native differences in null
  handling, operand evaluation, initialization and intermediate string limits.
  Tests cover canonical forms, legacy BSON, scopes, cursors, atomic updates,
  malformed string bytes and invalid custom character sequences. The remaining
  semantic/resource audit stays open.
- `$replaceOne` replaces the first matching byte sequence and prepends once
  for an empty match. It preserves argument validation before null handling,
  deferred classic evaluation and native binding rewrites, including nested
  replacement results used by strings and arithmetic. Tests cover canonical
  forms, BSON types, variables, cursor batches, atomic updates and size limits.
  Arbitrary string bytes survive these paths. Malformed field/variable names,
  full error payloads and the remaining semantic/resource audit stay open.
- `$replaceAll` replaces nonoverlapping byte sequences. An empty search inserts
  at every byte boundary, which can produce malformed UTF-8; BSON responses and
  pipeline updates retain those bytes. The expression uses classic execution,
  evaluates its children before type checks, checks types before null handling,
  and defers its own evaluation during optimization. It checks the 125 MiB builder
  limit before the classic 16 MiB string limit. Tests cover canonical forms,
  raw and legacy BSON, scopes, nested expressions, cursors and atomic updates.
  Remaining expression dependencies, malformed names, complete error payloads
  and the wider optimizer/resource audit remain open.
- `$regexFind`, `$regexFindAll` and `$regexMatch` use PCRE2 10.40. They preserve
  optional capture nulls, code point indexes, nonoverlapping matches and empty
  match advancement. Constant patterns compile during optimization while the
  expressions retain their evaluation phase. Classic and native paths keep
  their distinct validation order, null/missing/undefined behavior and errors.
  Tests cover BSON output, canonical forms, nested bindings, scopes, cursors,
  pipeline updates and both sides of the 125 MiB result-allocation limit.
  The larger subject-size sweep is still running. Complete error payloads,
  malformed legacy text/names and the broader semantic/resource audit remain open.
- `$concatArrays` joins array operands, `$reverseArray` reverses their top-level
  elements, and `$range` constructs BSON Int32 sequences with an exclusive end.
  They retain the tested classic and newer group execution rules for nulls,
  missing values, operand errors, constant folding and integer conversion.
  Range construction checks its 100 MiB estimate before allocating elements.
  Concatenation and array/object construction enforce the reference's logical
  allocation limit, including stored BSON and computed container costs.
- `$setDifference`, `$setEquals`, `$setIntersection`, `$setIsSubset` and
  `$setUnion` deduplicate array members using BSON numeric equality while keeping
  their BSON types. Tests cover constant caching, operand errors and nulls in
  classic and newer group execution. Union counts unique values toward its
  allocation limit. Set result ordering is unspecified; newer execution uses a
  canonical order for nested sets and group keys.
- `$allElementsTrue` and `$anyElementTrue` test array members without flattening
  nested arrays. `$in` compares array members using BSON equality. `$indexOfArray`
  returns the first matching position within optional bounds that fit nonnegative
  32-bit integers, or `-1`. Constant input arrays retain all matching positions in a lookup cache.
  Index lookup checks its input and bounds before evaluating the search value;
  nullish input returns null. Tests preserve the distinct classic/newer errors
  for array truth tests and the parser's group-execution compatibility decisions.
- `$objectToArray` converts object fields into ordered `k`/`v` pairs.
  `$arrayToObject` accepts two-element arrays or `k`/`v` objects. Repeated output
  keys keep their first position and take their last value. Nullish inputs
  return null. The pinned reference's newer executor rejects reversed `v`/`k`
  field order, while classic execution accepts it. Conversion tests cover
  writes, variables, cursor batches, BSON representation and allocation limits.
  Duplicate fields in source BSON remain an ingestion and diagnostics audit item.
- `$getField` reads a literal key, including dotted and dollar-prefixed names,
  and accepts a computed field name. `$setField` and `$unsetField` require a
  constant string name. Mutations preserve field order and removed field slots;
  restoring a removed key restores its original position. Nullish inputs return
  null before evaluating a mutation value. These expressions retain deferred
  child evaluation and classic execution, with cursor cache and allocation
  accounting tested against the pinned reference.
- Expression `$let` binds variables in lexical scopes. Initializers read the
  outer scope, and only `in` sees the new bindings. Nested scopes can shadow
  names and rebind `CURRENT` while retaining the original `ROOT`. Each
  evaluation owns its bindings, including concurrent and interleaved cursors.
  Classic execution evaluates every initializer. Newer grouping retains the
  tested constant propagation, unused binding elimination and binding reuse
  behavior, including differences between keys and accumulator inputs.
- `$map`, `$filter` and `$reduce` evaluate array elements in nested lexical
  scopes, including local `CURRENT` rebinding and outer command variables.
  Nullish inputs produce null; empty inputs retain each operator's evaluation
  order. `$filter.limit` uses a positive integral 32-bit value and is rejected
  under strict Stable API v1. Mapping and reduction enforce the default 100 MiB
  memory bound; reduction also checks accumulated nesting depth periodically.
  These operators force classic expression execution in grouping. Configurable
  server limits, cancellation and the remaining semantic audit are pending.
- `$zip` combines array positions, truncating to the shortest input or padding
  to the longest with defaults. Nullish input returns null. Defaults are
  evaluated only when input lengths differ, including defaults for columns
  that need no padding. Missing defaults retain internal array positions through
  expression evaluation, sorting and grouping spills. BSON output omits these
  positions; query predicates see that compacted representation. The operator
  enforces the default expression output allocation limit and uses classic
  grouping execution. Folded object constants retain the distinct allocation
  behavior of source queries, absorbed projections and residual pipeline stages.
- `$sortArray` orders whole values or compound field keys. It preserves the
  tested BSON ordering, literal dotted fields, numeric array path components,
  nullish inputs and executor-specific errors. Field comparisons enforce the
  default BSON size and buffer limits. Classic document comparison retains
  visited field caches for subsequent allocation accounting. Input order from
  set expressions and equal-key ordering remain unspecified. Planner nesting
  checks cover optimized constants; planner byte limits and collation remain open.
- `$median` and `$percentile` expressions select exact quantiles from numeric
  array members, preserve requested percentile order, and also accept numeric
  scalars. Arrays ignore NaNs; scalar NaNs retain their sign and payload during
  double conversion. Evaluation remains deferred through constant inputs and
  unused branches. Shared selection utilities preserve the pinned reference's
  equal-value permutations. Direct-field quantile predicates retain its tested
  operand behavior when filters move across renames.
- `$expr` uses the implemented expressions in find, update and delete filters.
  Filters and projections share clock bindings. Parse errors precede constant
  folding, and find folds the filter before the projection. Catalog filters
  retain runtime evaluation. Upserts, nested element matches, positional find
  projections and array filters enforce their tested expression restrictions.
  Find command `let` binds constants for filters and computed projections, with
  declaration-order evaluation, field-dependency checks and cursor isolation.
- `aggregate` supports collection scans, `$match`, `$skip`, `$limit`, `$count`,
  `$set`, `$addFields`, `$project`, `$unset`, `$replaceRoot`, `$replaceWith` and
  `$unwind`, `$sort` and `$group`. Unwind streams array elements across batches, supports dotted paths,
  preserves null/empty inputs when requested and writes BSON Int64 array indexes.
  Nested unwinds retain shared inputs and resume downstream expansions first.
  Limits discard upstream work while allowing downstream expansion to finish.
  Sorts retain shared rows in memory and spill bounded runs into anonymous files.
  They support compound BSON keys, arrays, skip/limit absorption and `allowDiskUse`.
  Source sorts retain their collection dependency; residual sorts can finish their
  source and continue after a collection drop. Counts and unwinds can precede or
  follow a sort. Metadata producers and index-backed sort plans remain pending.
  Transforms use shared values, so large intermediates can be filtered or reduced
  before final BSON serialization. Independent filters move before projections,
  including supported field renames and split conjunctions. Parsing precedes
  expression folding; one clock snapshot applies across stages and cursor batches.
  Command `let` binds constants in declaration order and retains them across cursor
  batches. Variables support dotted object/array traversal and `CURRENT` rebinding.
  Bindings reject document references even in dead branches; each command and
  cursor retains its own values.
  Source queries and residual stages have separate execution state. Residual
  stages contribute field dependencies before the source cursor is planned.
  Source projections remove unused fields without discarding fields read by an
  earlier expression. A source that needs no fields retains a count and one
  shared empty document, including when a pushed limit removes the row cap.
  Constant projections and empty added-field stages retain their residual
  execution where required by the reference's cursor behavior. Residual
  pipelines buffer source batches with an initial 32-row allowance that doubles
  on each full source batch, subject to the reference's 4 MiB document-storage
  allowance. BSON-backed and computed source documents have separate accounting;
  computed projections account for reserved fields, nested values and the field
  cache copied when an expression takes ownership of the source. Source limits
  remove the count allowance. Drained sources release their collection dependency
  while buffered rows remain readable. Counts do not retain their entire input.
  Cursors also retain one output deferred by the response byte limit. Tests cover
  first batches, `getMore`, zero-size initial batches, collection changes, output
  size and depth errors, and several identifier access plans. Zero skips are
  removed after pipeline validation so they do not obstruct identifier plans.
  Remaining cache layouts and deprecated BSON memory accounting, optimizer
  rewrites, broader sort plans and other stages remain pending.
- `$group` supports expression keys and `$sum`, `$count`, `$avg`, `$first`,
  `$last`, `$min`, `$max`, `$push`, `$addToSet`, `$mergeObjects`, `$stdDevPop`
  and `$stdDevSamp` accumulators, plus `$firstN`, `$lastN`, `$minN`, `$maxN`,
  `$top`, `$bottom`, `$topN`, `$bottomN`, `$median` and `$percentile`.
  Numeric grouping keys compare across BSON number types. Hash collisions use
  complete BSON value comparison, and shared keys retain their container graph.
  Sums retain integer low bits and separate decimal totals; averages preserve
  the reference's decimal precision. Standard deviation converts numeric inputs
  to doubles and merges online second moments across spills. Non-numeric values
  are ignored, and NaN signs and payloads follow the selected execution path.
  First/last N initialize their capacity from the expanded group key and retain
  bounded sequences without reserving the requested capacity. Their parser,
  numeric validation and error timing follow the selected execution path.
  Min/max N ignore nullish inputs, compare whole BSON values, and return sorted
  bounded selections. Classic execution retains ordered ties; the newer path
  preserves the pinned reference's heap and output-sort permutations, including
  equal numeric values with different BSON representations. Dynamic switches in
  newer N initializers and inputs use their execution-specific error code.
  Newer firstN stops evaluating inputs after reaching its capacity; classic
  firstN continues evaluating them. Invalid computed nonnumeric N states preserve
  input-error precedence, including min/max skipping nullish inputs.
  Top/bottom keep compound sort keys separately from selected outputs. Their N
  forms return selections in sort-pattern order. Bounded heaps retain missing
  outputs as null and preserve BSON types, classic ties and newer heap ordering.
  Sort-key paths follow each execution path's numeric-field and array traversal
  rules, including shared-prefix positional keys and parallel-array errors.
  Metadata sort patterns force classic grouping and validate availability before
  execution. Spill merges retain both keys and outputs.
  Median and percentile grouping use bounded t-digest summaries with numeric
  conversion, separate infinity counts and centroid merges across spills. They
  ignore nonnumeric inputs and NaNs, preserve the requested percentile order and
  return doubles or nulls. Their window forms remain pending.
  Groups spill bounded partial-state runs
  when disk use is allowed, preserving input order for first, last and push.
  Tests cover memory limits, spill cleanup, NaN payloads, composed stages,
  expression errors and source mutations between cursor batches. Supported
  source prefixes preserve the reference's classic/newer accumulator differences
  and rereading of rows after index-plan selection. Array and type expressions
  retain classic execution even after constant folding or dead-branch removal.
  Boolean simplification inside group expressions and surviving stages between
  groups also affect execution selection. Remaining accumulators,
  DISTINCT_SCAN/first/last index rewrites, covered count plans, full optimizer
  and memory accounting audits, collation and distributed grouping are pending.
- `delete` uses the same predicates for one or all matching documents, with
  ordered/unordered batches and write counts. Multi-deletes stage up to ten
  documents or 2 MiB before committing. Timed yields release the transaction;
  staged records are then refetched and checked against the original predicate.
  Record incarnations protect replacements, and collection generation checks
  reject dropped or renamed collections. Draining has a default 5 ms budget
  and resumes remaining records in a new transaction. Predicate errors discard
  the current batch; previously committed batches survive. Failed statements
  contribute no delete count. Custom budgets, natural record order, index-backed
  delete plans, cancellation and distributed execution remain pending.
- `update` supports replacements, `$set`, `$unset`, `$setOnInsert`, `$inc`,
  `$mul`, `$min`, `$max`, `$rename`, `$currentDate`, `$bit`, `$push`, `$addToSet`,
  `$pop`, `$pull`, `$pullAll`, dotted
  object and array paths, positional `$`, all-element `$[]`, filtered
  `$[identifier]` with `arrayFilters`, and upserts. Replies report matched
  and modified counts, inserted identifiers and indexed statement errors.
  Each document change commits atomically. Earlier successful documents remain
  committed if a later document in a multi-update fails. Ordered batches stop
  at the failed statement; unordered batches continue.
  Upserts create a missing collection before per-statement parsing, including
  when a later update or filter error leaves the collection empty.
- Numeric updates preserve BSON types, promote Int32 overflow to Int64 and
  reject Int64 overflow. Decimal128 arithmetic rounds to 34 significant digits
  and handles subnormals, signed zero, infinity and NaN. True no-ops preserve
  the stored representation; NaN arithmetic still counts as modified.
- Renames move fields across objects and reject array traversal. Bit updates
  preserve integer widths and apply `and`, `or` and `xor` in operand order.
  Current-date updates generate dates or timestamps and count as writes even
  when the date's milliseconds are unchanged. A local timestamp counter spans
  connections and retains consumed ticks after a failed document update.
- Inserts and replacement updates generate a timestamp for each top-level
  `Timestamp(0, 0)` field other than `_id`. Nested values, modifier updates and
  pipeline updates retain zero, including modifier and pipeline upserts.
  Inserts prepare groups of up to 500 documents or 256 KiB before execution.
  A regular group commits in one storage transaction. On a validation or
  indexing failure, the command retries individual prepared documents in
  order and honors the ordered flag. Capped inserts run individually.
  Duplicate-key failures retain the group's consumed ticks. Replacement
  preparation precedes query parsing and consumes ticks even without a match.
  `bypassEmptyTsReplacement` preserves literal zero on inserts and replacements
  and is rejected with strict Stable API mode.
- Array pushes accept `$each`, `$position`, `$sort` and `$slice`, applying
  insertion, sorting and slicing in that order. Add-to-set preserves existing
  values and appends the first representative of each new value, using exact
  BSON equality. Pull supports literal values, object predicates and the
  implemented value predicates. Array removals retain the order of survivors.
  Sorting a nonempty array counts as a write even when its bytes stay equal.
  Tests check sort-key order and membership when equal keys have no fixed order.
- Dynamic array paths select elements from the document before mutation and
  merge matching update branches per element. Nested arrays retain element and
  field execution order. Filter errors are detected before mutating that array;
  overlapping selected paths fail before applying the merged element update.
  Two filter passes avoid retaining every element/filter match combination.
  Literal updates below an existing dollar-prefixed root preserve that root;
  creating or directly replacing such a root still validates its name.
- Update pipelines support `$set`/`$addFields`, `$project`/`$unset` and
  `$replaceRoot`/`$replaceWith` with the implemented expression subset. Stages
  read sequential snapshots; fields in one stage read the same input.
  Root/current/removal variables, `$$NOW` and standalone `$$USER_ROLES` are
  available. `$$CLUSTER_TIME` snapshots the local clock after timestamp generation
  initializes it. All statements in an update command share the same expression
  constants, including when an earlier statement generates newer timestamps.
  Shared intermediate values can exceed the final BSON size limit.
  Array and object expressions retain a logical memory budget. Exact reference
  allocation accounting for opaque values remains an audit item.
- Idempotent basic `create`, `listCollections` with names/types and catalog
  metadata, `drop`, `dropDatabase`, and `renameCollection` within or across
  databases. Listings use the query matcher over catalog metadata and preserve
  snapshot cursors. Renames support boolean `dropTarget` and enforce the tested
  Stable API restriction.
- `listIndexes` by collection name or UUID returns durable `_id_` and supported
  secondary index specifications. It supports catalog batching, build metadata,
  optional build-info wrapping, numeric build flags and their Stable API
  restrictions. Its snapshot survives collection or database drop and rename.
  UUID lookup ignores stale database generations. Remaining catalog formats,
  time-series index options, positive command deadlines and causal read concerns need further
  coverage.
- `setIndexCommitQuorum` validates quorum values and index names. Standalone
  builds have no adjustable replica-set quorum. `createIndexes` rejects a
  specified quorum after parsing it.
- `reIndex` rebuilds the identifier and secondary trees from stored records.
  It keeps the collection UUID, validators, records and locators. New index
  trees become visible in one catalog commit. Collection scans can continue
  across a rebuild. A cursor that still needs a replaced tree can fail with
  `QueryPlanKilled`. The local write gate spans the rebuild, so other writes
  and new snapshots can wait, including on unrelated collections.
  **Storage upgrade**. A successful rebuild writes a version 4 collection
  catalog record with a separate identifier tree. Older builds that only read
  versions 1 through 3 cannot open that catalog. Existing catalogs are
  readable without conversion until the collection is rebuilt.
- `compact` and `autoCompact` work on the local RocksDB ranges backing a
  collection and its ready indexes. Estimates use physical SST sizes and live
  records. Actual reclaimable space depends on compression, snapshots and
  file layout. The default target is 20 MiB. Background settings are local
  to this process. A running native range compaction can delay cancellation.
- `fsync` waits for a native flush. With `lock: true` it also excludes
  mutations and retains files for an **atomic filesystem snapshot** of the
  entire storage directory. Background file changes can continue. Copying
  files one at a time can give an inconsistent backup. Keep a control
  connection available to run `fsyncUnlock` once per successful lock.
  Disconnecting a client leaves its locks in place. Reads continue during
  a lock. Writes can wait, time out via `maxTimeMS` or be interrupted by
  `killOp`. `currentOp` reports the lock and `lockInfo` lists its holder
  and waiting client operations. These diagnostics cover the backup lock.
  Native storage locks and internal maintenance threads have separate
  implementations. A lock does not persist across server restarts.
- `collMod` updates ordinary views and changes visibility, TTL expiration or
  uniqueness on ready indexes selected by name or key pattern. Preparation blocks
  new duplicate keys, conversion checks existing duplicates, and dry runs preserve
  metadata. Combined index changes commit atomically and preserve open cursor
  identities. Collection validation options persist with these changes. Other
  collection options and the remaining command audit are pending.
- `w: 0` and `w: 1` writes; journaled local storage. No majority or replicated
  durability claims.

Unsupported query shapes and options return errors. Geospatial predicates,
projection metadata, remaining expressions, metadata sorts, automatic secondary planning,
remaining pipeline expressions/options, specialized indexes, remaining aggregation stages,
complete session lifecycle/expiration coverage, distributed transactions,
full authorization and TLS coverage, remaining change stream options and distributed execution remain
pending. Deprecated BSON wire cases and full validation rules need further
coverage. Positional match-tree optimizations, combined error ordering and
intermediate computed-array sizes also need a wider audit. Read preferences
currently cover only the mode field on the standalone endpoint.

## Storage and connection ownership

One physical STO table contains collection catalog records and BSON documents.
Collection identifiers separate namespaces; creation and document changes share
a transaction. Committed changes use the existing STO prepare/certify/apply
protocol and synchronous RocksDB persistence. Write transactions share a gate.
Read commands acquire a committed native snapshot under that gate, then release
it before evaluating expressions, sorting or copying catalog rows. Snapshot reads
reject mutations, certify database health and checkpoint-install epochs, and
complete at their original applied position without advancing the log. Concurrent
writes cannot change that snapshot or cause ordinary read-validation conflicts.
Old readers cannot repopulate an invalidated plan cache or restore database
presence after a concurrent drop. Update, delete, findAndModify and bulk-write
selection evaluate queries and update expressions outside the gate. Their commit
transactions recheck the collection generation, record incarnation and stored
BSON before mutating documents and indexes. Changed candidates are refetched;
multi-write cursors retain their progress. Empty upsert selections are rescanned
after a document mutation in the same collection. A durable collection revision
changes atomically with inserts, updates, removals, TTL expiration and stored
session refreshes. Writes and cleanup in unrelated collections do not invalidate
an empty selection. Older stores acquire a revision on their first mutation;
dropped-collection cleanup reclaims it with the other records. Delete batches
validate every candidate before applying any removal. Index maintenance and
native write certification still hold the gate. Same-collection progress and
full yield, DDL and storage-failure concurrency audits remain open.

The MongoDB store uses 1 KiB target RocksDB blocks with early boundaries,
indexes containing each block's full first and last keys, and whole-key Bloom
filters at ten bits per key. This reduces decompression of neighboring 16 MiB
documents during small metadata reads, absent-key lookups and bounded forward
scans. Snapshot iterators receive their
bounds before seeking and stop before advancing past their row limit.
Reverse seeks can still read a block beyond the endpoint in RocksDB 8.9.1.
The filters add space per key and smaller blocks add index entries. Retaining
full boundary keys also increases index size, especially with long keys.
Cache, write-buffer and compaction budgets retain their defaults. The policy
applies to new SST blocks; reopening a database does not rewrite its old blocks.
Other STO users retain the existing block policy.

STO's encoded command allowance is 32 MiB, including record and catalog framing.
Insert input documents remain limited to 16 MiB; generating a missing `_id` may
add 17 bytes to the stored record. Other writes retain their final-size checks,
except no-op and in-place updates of an already enlarged record. Find cursor
batches account for projected
documents, BSON array keys, response framing and the empty resume token. Reads
use one native snapshot iterator per batch and retain a projected row that
exceeds the batch budget. Intervening updates or deletes cannot change that
deferred result. Public storage scans also enforce a document-byte budget.
A single projected result may use MongoDB's additional
16 KiB result allowance. Computed containers check their accumulated size as
they grow, and oversized output returns an error without changing stored data.
Command BSON permits 32 KiB of envelope overhead.
Raft transport limits are separate and still need work before distributed
full-size document support can be claimed.

Aggregation batches account for the partially built response buffer and array
field names. `getMore` also reserves the pinned server's empty resume-token
size. A source row fetched beyond the batch byte boundary remains in the cursor,
so intervening updates and deletes cannot change that deferred output. Aggregate
scans and counts release the local storage gate while consuming their snapshot.
Cooperative cancellation is checked during execution; complete cancellation,
yielding, DDL invalidation and distributed execution audits remain pending.

Catalog records contain a persistent UUID, a data identifier and an incarnation
identifier. The reader also accepts the original 12-byte catalog format. Renaming
within a database preserves the UUID; renaming across databases assigns a new
UUID while moving the namespace mapping atomically. Dropping a collection commits
a cleanup marker with the catalog removal. A dedicated worker removes small
batches of orphaned records and resumes unfinished cleanup after restart.
Each batch commits its continuation with the deletions. Later batches skip
completed record kinds and already deleted keys, including index records.

Database drops atomically advance a persisted generation and enqueue catalog
cleanup. Readers immediately stop seeing collections from the old generation.
Cleanup checks generations so concurrent recreates and renames remain intact.
Both catalog cleanup and document cleanup use bounded transactions, with durable
continuation records. Database generation records remain as small tombstones;
removing them would risk making legacy catalog entries visible again.

`listDatabases` runs against `admin` and supports `nameOnly`, metadata filters
including `$expr`, local read concern, `authorizedDatabases`, help and deadlines.
With access control enabled it filters names before calculating totals.
It streams active catalog generations and
a database disappears when its last collection is dropped. Empty collections
still make a database visible. Name-only requests skip disk measurements.

`sizeOnDisk` estimates current RocksDB SST bytes for each active database's
catalog, documents, indexes and corresponding STO version records. Shared WAL
files and unflushed memtables are excluded; a newly populated database can
therefore report zero until flushing. Listing does not force a flush. The
measurements account for native compression and block layout and can change
as background flushing or compaction runs. They are physical estimates rather
than snapshot-isolated values. `totalSize` sums matched database rows, and
`totalSizeMb` truncates that sum to MiB; all three size fields use BSON Int64.
Physical byte counts naturally differ from MongoDB's storage engine.

`dbHash` and its alias `dbhash` calculate collection and database checksums.
Pass `collections` to select names. Each request reads one committed snapshot
of the catalog and the stored BSON. Capped collections use natural record
order. Other collections use the order of the `_id` index. Both orders
coincide for clustered collections. Concurrent writes can continue. The
result includes local collection UUIDs. For views the checksum covers the
physical `system.views` collection. Use MD5 values only for compatibility.

`dbStats` and its `dbstats` alias stream active collections and stored BSON to
report collection, object and index counts, exact logical data size and average
object size. They support scaling, free-storage output, local read options,
help and deadlines. MongoDB 8.0 excludes this command from Stable API strict
mode; the adapter returns that error for both names. Decimal128 scale values
use the reference's ties-to-even conversion, while doubles truncate. Existing
databases also reproduce the reference's double conversion of `scaleFactor` at
large integer boundaries.

Database statistics split current SST estimates between document records and
index trees, including their support records and STO versions. Shared catalog
records, WAL files and unflushed memtables are excluded. Immutable SST files do
not reserve reusable free space for individual collections or indexes, so the
optional free-storage fields are zero. Compaction releases obsolete SST files
to the filesystem. Filesystem capacity and unavailable bytes come from `statvfs`
at the actual database root. A missing database reports zero filesystem sizes;
an opened database whose last collection was dropped retains filesystem sizes
until `dropDatabase` or restart. These are local storage semantics; replicated,
sharded, authorized and specialized-collection statistics remain pending.


`collStats` and `collstats` report collection document counts, exact uncompressed
BSON bytes, integer average object size, per-index disk estimates and names of
unfinished indexes. Scaling truncates each size independently and clamps its
argument to the reference's positive Int32 range. Missing collections return
zero counts with the reference's missing-namespace field set. The command
supports local read options, help and deadlines; `waitForLock: false` can return
only the namespace when the local store is busy. Read-only scans retain no
per-document read set and do not advance the storage log. Storage measurements
follow the same SST accounting as `dbStats`; `indexDetails` is empty and there
is no WiredTiger diagnostic output. Specialized collections and the full
concurrency/operational audit remain pending.

For time-series collections, `collStats` returns the requested namespace
and a `timeseries` document with the physical bucket name, bucket count
and average size when populated. The `$collStats` storage and count options
report the bucket namespace and count. `countDocuments()` counts individual
measurements. Bucket activity is local to the running server and resets on
restart or collection replacement. Only committed batches publish the
insertion, update, rollover and reopening counters. More mixed batches,
cache pressure and concurrent writes need comparison.
Run `bash scripts/test_mongodb.sh compare timeseries_stats_cases node_timeseries`.

`dataSize` and `datasize` accept a full target namespace, independently of the
command database. They report stored BSON byte counts and object counts over
whole collections or inclusive-minimum/exclusive-maximum index ranges. Ordinary
ascending/descending compound indexes can supply a matching prefix; hidden,
sparse, unfinished and historically multikey indexes are excluded. Bounds extend
to the chosen index with direction-aware extrema. Estimates use the collection's
integer average size for bounded ranges; whole-collection estimates return the
full logical byte size and ignore stopping limits. Exact scans and bounded
estimates stop after exceeding `maxSize` or `maxObjects`, retaining the crossing
record and setting `maxReached`. Missing and empty collections omit `estimate`.

For a clustered `_id` range, numeric directions in `keyPattern` select
the natural ascending cluster key. If the default cluster collation is
non-simple and there is no compatible index, Mako returns `OperationFailed`
(96). A disposable MongoDB 8.0.38 standalone stopped on an internal
assertion in this case. The regression runs only against Mako.

The read-only executor measures raw record bytes and retains no per-document
read set. Indexed measurements fetch raw records only when needed; estimates
count matching entries. Unbounded limits follow Mako's physical natural order.
The command supports local read options, help, aliases and deadlines; it is
outside Stable API version 1. Authorization, distributed state, specialized
collections/indexes and the full operational/resource audit remain pending.

Numeric equality keys preserve integer precision and normalize signed zero,
infinities, NaN, and equivalent decimal representations. They retain the original
Int64 key format for exactly representable integers. Other numbers use an exact
coefficient and powers of two and five. This encoding supports equality only;
the ordered identifier index uses a separate, prefix-free encoding. It compares
normalized decimal significands and exponents without converting through f64.

Predicate comparisons apply BSON type bracketing. Nested objects use ordered
field comparison and arrays compare lexicographically. Numeric ordering uses
exact integer arithmetic for mixed Int32, Int64, Double and Decimal128 values;
it does not round all values through a double. NaN predicate handling and
deprecated binary subtype ordering have reference comparisons. Collation and
the full BSON/parser audit remain open.

Type predicates distinguish all BSON tags, including deprecated Undefined,
Symbol and DBPointer. `$mod` truncates numeric inputs toward zero and rejects
nonfinite or out-of-range operands. Bit predicates require exact integers or
binary values. Negative integers sign-extend above bit 63; binary values
zero-extend. Binary subtype 2 includes its embedded length in the tested bit
string. Masks retain their byte or position representation without expanding
large masks into individual bit positions.

Regex matching uses UTF mode. Unicode character classes follow PCRE2 pattern
options. Stored BSON regexes match the original pattern and option text exactly;
explicit `$eq` compares them as BSON values. Match/depth-limit failures return
nonmatches. Successful matches with a capture boundary inside a UTF-8 character
return error 12407700, as in MongoDB 8.0.38. Query cancellation, optimizer error
ordering, exact error messages and the full regex resource audit remain open.
The shared BSON codec preserves regex option order in nested values, identifiers,
JavaScript scopes, sort files and responses, overriding the BSON library's
automatic option sorting.

Sorters read through one native snapshot iterator, retain bounded runs and
merge two runs at a time. The read-only visitor preserves STO range validation. Disk-enabled sorts
spill around 32 MiB; disabling disk use allows 100 MiB of accounted row/key
storage before returning code 292. These estimates do not reproduce MongoDB's
allocator accounting. Small limits prune each run and merge to `skip + limit`
rows. Simple field projections can discard unused top-level fields when they
preserve every sort field. Other projections keep the original row and execute
only as results are requested. Dotted/computed projection planning, secondary
indexed sorts and sort memory/error behavior still need an audit. Individual large
records, key generation and merge inputs add working memory beyond the run
budget. Retained find-sort BSON buffers are compacted so spare encoding capacity
does not prematurely exhaust that budget.
Sorted cursors validate collection generations and release their files on
exhaustion, cancellation, expiry or shutdown. Sorting reads its native snapshot
without holding the local storage gate while scanning or merging. Full query
cancellation coverage and distributed execution remain separate work.

Identifiers larger than STO's 1 MiB key bound use a SHA-256 bucket and collision
slot. Lookups compare the complete canonical identifier within that bucket,
and insert/delete share the same storage transaction. A forced-collision test
checks that distinct identifiers cannot alias. Smaller identifiers retain their
existing inline key format, including keys exactly at the storage limit.

A persistent AVL index orders `_id` values using small tree links and separate
records containing document references and at most 8 KiB of comparison bytes.
Equal long prefixes compare the complete stored identifier. Balancing rewrites
small links, so even maximum-size identifiers fit the existing STO key and redo
limits. Inserts and deletes maintain the index in the document transaction;
rollback, rename, collection cleanup and database cleanup preserve consistency.
Startup backfills older collections in bounded transactions and resumes interrupted
backfills from durable progress records. The index root records its format version.

Find and aggregation source sorts on `_id` traverse this index in either
direction. Each continuation reads a fresh snapshot, while rows already held at
a byte boundary retain their original values. Computed aggregation projections
remain residual after source sorts, preserving the source cache's observed
mutation behavior. Computed projections without a source sort, skip or limit
can run in the source query, including under explicit identifier hints.
Find and aggregate accept `_id_` and `{_id: 1}` hints, and natural hints in
either direction. Index hints select the actual ordered index and disable point
lookup shortcuts. Natural hints force a collection scan and a blocking sort
when one is needed. Missing collections bypass unknown-index resolution while
still validating hint syntax and natural directions. Candidate identifier ranges
cover typed comparisons, membership, selected negations, type tests, modulo,
regex prefixes and simple computed comparisons. Residual predicates validate
each candidate. Interval unions and intersections seek only the relevant parts
of the tree in either direction.

Sorted compound OR branches over `_id` retain separate positions and prefetched
record references or fetched documents. Each branch applies its key or document
filter before duplicate references are discarded. Fetched documents preserve
their original BSON in an 8 MiB encoded cache with reusable anonymous disk
slots. The cache limit excludes keys, branch metadata and temporary decoding
space. A
durable incarnation token distinguishes deletion and reinsertion from updates;
updates remain visible when the selected reference is fetched. A buffered key
filter is not retested if replacement changes only the BSON type of a numerically
equal identifier. Outer document predicates still run after that fetch. Legacy records
without tokens retain a distinct identity until they are replaced. Tokens are
written and reclaimed with their documents. Buffered references and continuation
keys grow with the branch count; the complete memory and concurrency audit is
still pending.

Version 5 collection catalogs store documents by a collection-local 96-bit
insertion number. The unique identifier tree maps each BSON `_id` to its
record address. Updates preserve that address. Reinsertion allocates a new
one. The high water mark commits with the insert under storage key prefix
13 and travels with a renamed collection. Forward natural multi-writes stop
at the initial high water mark, including after a yield. Validation checks
both the address and the identifier tree. Older ordinary collections retain
their original `_id` addresses through catalog rewrites, index rebuilds and
upgrades. Version 5 databases require a reader that understands that format.

Record incarnations use a separate durable 96-bit increasing sequence, allocated in
the document's native transaction. The global sequence survives deletion,
namespace cleanup and restart. It also supplies new locators for legacy records
without generation tokens, while preserving their missing-token identity.
Client-visible ObjectIds keep the BSON generator. Internal identity order no
longer depends on its 24-bit counter, process randomness or wall clock.
On first upgrade, a streaming scan finds the largest existing generation or
forward locator before index backfill. Existing identities and their relative
order remain unchanged. The sequence occupies singleton storage key 12 with a
12-byte big-endian value. Exhaustion rejects new identities without wrapping.
Writing an upgraded database with an older executable is unsupported; later
opens use the persisted sequence without rescanning legacy records. These rules
do not establish a general ordering guarantee for equal MongoDB sort keys.

Unsorted compound identifier OR branches run sequentially with
independent positions. Their record history compares complete identities and
spills sorted runs after an 8 MiB accounting threshold. Run compaction bounds
the number of open files logarithmically; disk usage grows with the history.
Nested identifier ORs flatten in the reference's normalization order, and
repeated or redundant conjunctions are absorbed within its tested simplifier
limits. Index scans expose individual work steps, including interval gap seeks,
filtered keys and branch exhaustion, for candidate trials.
Outer residuals remain above the branch scan. Index-tag ordering controls
branch order. Cold trials for a compound identifier OR beneath common identifier
predicates compare branch scans with a scan over the common bounds. Candidates
normalize same-field equality/regex OR clauses to membership predicates before
enumeration, preserving literal `$eq` regex semantics and numeric aliases. They
advance one step per round with independent skip, limit and output stages, even
for an empty initial batch. Selection uses productivity, EOF and fetched-document
counts. The trial output cache retains up to 8 MiB of encoded shared-value graphs
and spills additional rows to an anonymous file; branch heads have separate cache
budgets. Graph storage preserves shared payloads and cursor field-cache layouts.
Large projected rows keep their values after record replacement and across
response byte boundaries. Result-size checks run when a cursor emits a document,
so a later aggregation stage can shrink an oversized intermediate value. Find
projections evaluate expressions before serializing the complete result, preserving
expression-error precedence. Aggregation preserves the distinction between source
projections and transforms left for later pipeline execution.
Planner checks measure canonical BSON size and nesting without expanding shared
constants. They enforce the 16 MiB plus 16 KiB object limit and 125 MiB buffer
limit on the captured planning paths. Buffer overflow is checked during traversal;
object size is checked after serialization. Canonical expressions retain variable
names, BSON numeric widths, argument order and projection wrappers. Source
aggregation filters and inclusion projections are checked even for missing
collections. Ordinary find plans clone each computed expression separately, while
aggregation serializes the whole leading inclusion projection. Literal identifier
lookups and known-empty filters bypass expression cloning. Native groups check
constant conversion before accumulator initialization. Command variables remain
references until their optimizer visits them, preserving deferred operators.
Remaining query/write planning paths, configurable limits and the full validation
and error-order audit are still open.
Unhinted identifier candidate trials share a collection-local plan cache across
find and aggregation. Entries start inactive and become active after a subsequent
trial meets their work threshold. Cached execution gets ten times the recorded
work allowance; exceeding it discards its trial rows and selects a fresh plan.
Keys parameterize predicates and include required projection fields, identifier
sort direction and strict API mode. Skip and limit share an entry. The cache
keeps at most 5,000 entries per collection and evicts the least recently used.
Committed drops and cross-database renames clear entries; renames within a
database preserve the source collection's entries. Aborted catalog changes
preserve the cache. Bounds and predicates are rebuilt for every request.

`$planCacheStats` returns a snapshot of active and inactive plans for a
collection. It requires local read concern and accepts `allHosts: false`.
Classic identifier and secondary trials record measured work, keys, document
fetches, rows returned and candidate scores. Cache identifiers and size
estimates are specific to Mako. The plan descriptions are partial.
Optional query and trial details are limited to 64 KiB per entry and 64 MiB
per process. Diagnostics can include literal values from earlier queries.

`planCacheSetFilter`, `planCacheListFilters` and `planCacheClearFilters`
manage allowed index names and key patterns for a query shape. MongoDB 8.0
deprecates these commands. A matching filter takes precedence over a hint.
The planner can still use a collection scan. The explain and cache diagnostic
rows report `indexFilterSet`. Filters survive index changes and same-database
renames. Dropping a collection, moving it to another database or restarting
the process removes its filters. The size of a collection's filter list is
bounded by one BSON response. Coverage still depends on Mako's shape
canonicalization and supported index plans.

Cached plans use the effective locale. A targeted `planCacheClear` or
index filter uses the collation supplied by the command that recorded
the plan. For direct reads, an omitted collation and an explicit simple
collation match the same filter. Aggregation supplies the effective
locale to its source query. Filter listings and `createdFromQuery`
include normalized locale options.

`planCacheClear` removes all entries in a collection or entries matching
the query, projection dependencies, sort and command collation. Removal
covers both strict API modes and inactive entries. A `$natural` sort in
either direction matches an unsorted shape. Other collections and open
cursors retain their state. Missing collections succeed before shape
parsing. Malformed requests and help requests preserve cached choices.
The command is outside Stable API version 1. Uncommon shape operators,
generic options, concurrent replanning and deadline edges remain open.
The collection-size work allowance currently counts index nodes after the fixed
10,000-step budget; this avoids decoding documents but remains a linear traversal.
Remaining per-operator index tightness, general Boolean/common predicate rewrites,
multiple OR choices, covered and blocking-sort candidates, canonical query and
aggregation dependency rewrites, query settings,
automatic secondary planning, collation and the broader resource audit remain separate work.
Natural-scan tests verify insertion order and its reverse on new standalone
collections. A unique explicit sort key is still required for portable ordering
across instances and storage engines.

Explicit `find` and `aggregate` hints can use ordinary secondary indexes by name
or key pattern.
Secondary reads validate the BSON depth of each visited index key, including
all compound fields and descending components. Builds and writes compare encoded
keys and can accept a boundary value that later overflows when read through the
index. Physical document reads remain available. Ordinary cursors and blocking
sorts now use the same entry/seek scan routine as trials and merged scans;
errors on visited keys occur before residual bounds and document filters.
Scans apply compound bounds before multikey deduplication, seek through equality
prefixes, and combine shared array bounds only within the same object `$elemMatch`.
When the leading field has no usable predicate, a hinted scan visits the whole
index and leaves trailing predicates for document filtering. Usable leading
predicates with unrestricted bounds retain their array scope for compounding.
Eligible point unions can merge up to 200 ordered scans to supply a suffix sort.
Each merge branch advances through individual index entries and gap seeks. Its
work-step, seek, deduplication and EOF behavior matches 288 pinned reference
traces.
Single-plan conjunctions now retain predicate scopes while assigning bounds to
index fields. Independent predicates on a trailing array field use the first
compatible canonical predicate; predicates in the same array-element scope can
combine. The single-index candidate family matches 707 reference assignments,
including nested scopes, duplicate comparisons and the 64-plan cutoff.
Eligible competing FETCH/IXSCAN assignments now run cold trials, completing each
round before ranking by productivity, EOF, fetched documents and BSON-aware
index-bound prefixes. Trials prepare even for an empty first batch and own their
projected results. Trial rows share an 8 MiB cache with anonymous-file spill;
continuation keys use a separate shared 8 MiB slot cache. The winner resumes its
live scan after consuming those rows. Native fixtures check all candidate work
and winner scores against 254 reference trials. Equally ranked object-scope
candidates can have different ordering across reference-server runs.
Multikey trials also admit regex, modulo, type, null, array and negated predicates.
Each candidate evaluates its FETCH predicates in index-assignment order, including
inside object `$elemMatch`, so short-circuiting and regex errors follow the selected
access path. Exact predicates may be rechecked; projection keeps the original
query for positional matching. Value `$elemMatch` supplies bounds only when every
child is indexable. Compound seeks complete BSON type boundaries before appending
trailing fields, preserving minimum values such as boolean false and numeric NaN.
An additional 1,032 reference families check candidate work and winner scores.
Key-filter stages, intersections, blocking-sort and merge trials, ambiguous
numeric endpoint provenance, broader canonicalization and automatic plans still
need trial support. Those families retain the existing conservative scan path.
These cursors retain the index identity, planning-time multikey decision and
record incarnations across batches. Buffered merge heads check that their original
index key still exists before fetching the current document. Removing that key
invalidates the head; updates to unindexed fields remain visible at fetch time.
Remaining multikey predicate families, general compound OR plans, covered and
automatic secondary plans, other command families and the remaining resource
audit are incomplete. Exploded scans cap branch count and additional bound bytes.
Retained continuation keys and physical record keys share an 8 MiB cache, spilling
excess bytes to one anonymous file with reusable slots. Sort comparisons read
spilled spans in 8 KiB chunks. Fetching or resuming one branch can temporarily
materialize its full key; the wider transient-allocation audit remains pending.

Aggregation retains its own source projections, skip/limit stages, source byte
budgets and residual pipeline buffers while using the shared secondary entry/seek
and merge executors. A compatible index supplies sort order directly; other source
sorts use the aggregation sorter. Index identities remain dependencies until the
source is drained, so buffered residual rows can survive index removal after EOF.
Deep-key errors preserve the distinction between opening a cursor and advancing it.
When the index supplies every sort field and the bounds enforce the query,
blocking sorts retain encoded index keys and record incarnations, then fetch each
document as it is requested. This preserves updates made after sorting and skips
records whose original index entry was removed. Encoded keys retain their lexical
order through anonymous-file spill runs.

Eligible aggregation FETCH/IXSCAN alternatives reuse the secondary cold-trial
executor. Its output adapter shares the pipeline projection, materialization and
empty-document representation with primary-index trials. Each candidate owns its
cardinality counters and results before the first batch, including batch size zero.
A direct `$count` after an eligible trial prepares its blocking result before
opening that batch, matching the reference's group lowering. It retains a count
and the index dependency until the source consumes the result.
Covered plans, automatic secondary selection, other command families, general OR,
intersection, blocking-sort and merge trial families, and the full resource and
concurrency audit remain incomplete.

The `$firstN`, `$lastN`, `$minN` and `$maxN` array expressions evaluate `n`
before their input, require an array, and share bounded retained-value state
with grouping. They preserve the reference's deferred evaluation and direct
field-renaming behavior. First/last retain nullish array elements; min/max
ignore them. Memory limits apply to retained values even when a later expression
reduces the result to its size. Numeric bounds do not cause an upfront allocation.
Unbound `$$SEARCH_META` resolves as missing in ordinary queries and find
projections; aggregation and update pipelines retain their metadata validation.

The `$add` and `$multiply` expressions preserve numeric type promotion, integer
overflow to double, decimal rounding and null propagation. Addition accepts one
date and rounds numeric contributions at the reference's conversion boundaries.
Only leading constants fold; later operands retain their order. Group execution
preserves the reference's separate type-error codes and its balanced evaluation
at 100 operands, including null-leaf errors and floating-point rounding.

The `$mod`, `$round` and `$trunc` expressions preserve numeric widths, decimal
precision, signed zero and special values. Rounding uses ties to even; truncation
uses the reference's decimal conversion of binary doubles, so truncating double
4.56 to two places yields 4.55 while decimal 4.56 remains unchanged. Precision
accepts the inclusive range from -20 through 100. Group keys, accumulators and
N initializers retain their separate evaluation and error-order behavior.

The `$bitAnd`, `$bitOr`, `$bitXor` and `$bitNot` expressions operate on Int32 and
Int64 operands, preserving sign extension and result width. Nullish operands
return null. The variadic operators flatten same-operator children and fold
constants after dynamic operands. Their presence selects classic group execution,
including expressions optimized away from a dead branch.

The `$mergeObjects` expression merges object operands in order. A single array
operand contributes its immediate members; multiple operands must each be an
object or nullish value. Later fields replace earlier values while retaining
field order. Missing, null and undefined operands are ignored. Nested objects
are replaced as values. Fully constant expressions fold during optimization;
other expressions retain operand boundaries and evaluate when a document is read.
Group accumulators share the field-merging implementation.

Document-local `$sum`, `$avg`, `$min`, `$max`, `$stdDevPop` and `$stdDevSamp`
expressions share numeric state with grouping. A single array operand contributes
its direct members; multiple operands remain separate values. Sum, minimum and
maximum flatten eligible nested reductions and fold constants after variable
operands, preserving observed numeric rounding and BSON ties. Average and
standard deviation retain their reduction boundaries. Decimal128 conversion
preserves canonical NaN payloads in quantile and standard-deviation expressions.

Each accepted connection owns its STO worker. Connection threads reserve
8 MiB stacks for nested BSON decoding and response construction. The listener
allows 128 active connections by default to accommodate concurrent GridFS
uploads. Set `--maxConns 32` to restore the previous limit. Raising the limit
increases potential memory and worker use. Clean idle sockets remain usable
before and between messages. A 60-second I/O timeout bounds a stalled partial
frame or blocked response write. Server shutdown closes live sockets
before joining workers. Cursors belong to the shared server registry so a driver
can use a different pooled connection for `getMore`. Every cursor retains its
Stable API parameters. Continuations must match both the value and presence of
`apiVersion`, `apiStrict` and `apiDeprecationErrors`; a mismatch returns
`APIMismatchError` without advancing or closing the cursor. Namespace and request
validation precede this check. Data cursors check their
collection incarnation before continuing; catalog cursors retain a snapshot.
If a collection returns to its original namespace before `getMore`, a rename
within the same database can preserve the cursor, matching the reference server.
Sessionless cursors expire after ten minutes of inactivity. Session cursors use
the persisted logical-session lifecycle. The registry imposes no shared
cursor-count or memory cap; each blocking executor enforces its own budget.
Find and aggregate default to 101 initial rows and accept larger requested
batches. An omitted or zero getMore count imposes only the byte limit. Catalog
initial batches also default to the byte limit. Numeric batch options follow
the tested BSON conversions, including fractional, nonfinite and decimal values.
getMore requires a BSON Int64 cursor identifier. Initial catalog batches use
the reference's conservative array-key estimate; later batches use cursor
response accounting.
Catalog snapshots stream into
anonymous temporary files and retain only a small read buffer between batches.
They can exceed 16 MiB while each batch remains bounded. Cursor exhaustion,
explicit cancellation, expiry and process exit release the temporary file.
Catalog copying releases the local storage gate after acquiring its native
snapshot. Temporary disk capacity limits the resulting catalog cursor's size.


Session metadata is accepted on implemented commands. The adapter validates
logical session UUIDs, user digests, nested transaction identifiers and outer
transaction fields, and binds find, aggregate, catalog and bulk-write cursors to
their creating session. A rejected session continuation does not advance or
close the cursor. Session identity is independent of the TCP connection.
Transaction requests receive standalone-server errors before document mutation.

`commitTransaction` and `abortTransaction` recognize their typed fields, recovery
tokens, Stable API v1, help, admin-database restrictions, concerns and session
metadata. A bare admin request returns `CommandFailed` 125; a valid transaction
number with a session returns the standalone `IllegalOperation` 20. Session
initialization precedes help and runtime concern checks, so some rejected requests
still refresh session activity. `abortTransaction` accepts majority read concern;
snapshot read concern still requires replication. Replicated commit, abort,
recovery and distributed transaction execution remain pending, along with the
remaining generic arguments and complete validation and resource audits.

These transaction commands also parse `clientOperationKey` and `$clusterTime`,
accept the ignored `stmtId`, and preserve raw database-name bytes in errors.
Ordered BSON fields retain duplicate diagnostics, including nested session,
recovery-token and concern fields. Invalid command fields return BSON errors
without closing the connection. Optional nulls and BSON type checks follow the
captured reference order. Document sequences are ignored by these two commands
after framing validation. Internal generic arguments and duplicate handling for
other commands still need an audit.

Session start/end/refresh/kill commands, persisted session records, ordinary TTL
expiration and cooperative operation cancellation are implemented in the local
endpoint. With `--auth`, session IDs include the authenticated user digest.
Ending a session queues removal. A successful cache
flush removes its persisted record and interrupts an executing cursor with
`CursorKilled`. It leaves ordinary running commands alone. Killing a session
interrupts its current operations with `Interrupted` and closes its cursors.
Both commands permit later reuse of the session ID.

The storage-backed handshake advertises `logicalSessionTimeoutMinutes`, including
when periodic refresh is disabled. Background refresh starts immediately and
measures its interval from the start of each run. A delayed run does not add a
full interval after completion. Long query and update-expression evaluation
permits concurrent cache refresh and unrelated writes. The storage-free protocol
endpoint has no session cache and omits the timeout. Authenticated identity
binding, retryable writes,
causal consistency, transactions, distributed execution and complete validation,
cancellation, failure and concurrency audits remain required. See
`session_*_cases.py` and the latest plan checkpoint.


## Live operation diagnostics

`currentOp` and `killOp` inspect and interrupt active local client operations.
The `$currentOp` source runs with `aggregate: 1` against `admin`, and composes
with the implemented aggregation stages. Empty initial batches defer the
operation snapshot until getMore. `idleConnections` and `idleCursors` include
connection metadata and cursor activity; cursor counters and the originating
command remain available across batches. Source deadlines retain their remaining
processing budget across getMore calls, excluding idle time.

Running writes report their current statement. Diagnostic truncation preserves
comments, including comments on originating cursor commands. Mako reports its
own query framework and scan descriptions. Authentication, distributed operation
IDs, background/transaction diagnostics, complete option/wire behavior and the
full resource and concurrency audit remain pending.

The operation checkpoint passes 254 Rust tests, 10,204 registered session and
diagnostic checks, 3,448 aggregation checks, 7,214 group/sort checks and 64 Node
scenarios. Formatting, Clippy and the build pass. Captures and executable/source
hashes are indexed in `tests/mongodb/operation_observations_provenance.json`.
A subsequent ObjectId counter-boundary reproduction matches the earlier full
run's descending-index partial-write difference. Durable record sequencing now
prevents that reproduction; the original run did not capture its identity tokens.
The later full operation run failed a database-listing assertion that required
success within a one-millisecond processing budget. That parser test now has a
generous budget, and separate stress cases assert expiration. A complete-suite
pass is still required.


## Read processing deadlines

`find`, ordinary `aggregate`, `count` and `distinct` accept positive `maxTimeMS`
and interrupt scan and expression execution with `MaxTimeMSExpired`. A live
cursor carries its remaining processing budget across batches. Idle time between
requests does not consume the budget, and successful batches deduct elapsed
processing time. Expiration during getMore disposes of that cursor.

On an ordinary cursor, getMore rejects its own `maxTimeMS`, including zero,
without advancing or closing the cursor. On a tailable `awaitData` cursor,
it sets the wait limit for one call. Typed find, aggregate and
getMore diagnostics follow the captured BSON conversions. Legacy count and
distinct use the shared numeric rules, including Decimal128 truncation and NaN
conversion. Database-list filter expressions share the command deadline too.

This checkpoint passes 265 Rust tests, formatting, strict Clippy, the build,
29,397 distinct Python comparisons and all 65 Node scenarios across 62 driver
files. The 870 new Python cases cover typed arguments, runtime expiration,
deferred cursors, idle intervals, rejected continuations and database filters.
The Rust cursor tests force an exhausted budget and check cumulative deduction.
Evidence is indexed in `tests/mongodb/read_deadline_observations_provenance.json`.

Default read deadlines, remaining validation-order
combinations and complete cancellation/resource/concurrency audits remain open.
The command inventory remains 36 partial and 124 pending. Authentication,
retryable writes, replicated transactions and distributed execution remain
required for the overall compatibility goal.


## Ordinary read concerns

`find`, ordinary `aggregate`, `count`, `distinct` and `getMore` accept the local,
available and majority concern levels supported by MongoDB's standalone mode.
The local deployment does not provide replicated majority guarantees. Snapshot,
linearizable and causal reads return the captured standalone errors; count has
its own snapshot rejection and getMore disallows `afterClusterTime`.

Read requests share generic argument validation and retain ordered BSON for
concern parsing. Tests cover duplicate outer and nested fields, null and
undefined values, deprecated BSON types, raw string bytes, timestamp conflicts,
provenance, optional OpTime terms and exact numeric conversions. `$currentOp`
keeps its separate local-only policy and uses the same ordered parser. Rejected
getMore concerns preserve the cursor for a subsequent valid continuation.

This increment passes 267 Rust tests, formatting, strict Clippy, the build,
37,697 distinct Python comparisons and all 66 Node scenarios across 63 driver
files. The 5,036 new Python cases include wire checksums, unacknowledged requests,
live cursor histories, parser ordering and collection-state comparisons. The
native suite compares 2,149 exact reference BSON command/reply pairs. Evidence
is indexed in `tests/mongodb/read_concern_observations_provenance.json`.

Replicated concerns, snapshot and causal execution, default read/write concern
configuration, remaining generic arguments and full validation/resource audits
remain open. The inventory still has 36 partial and 124 pending commands; a
complete-suite pass and the remaining implementation stages are required.


## Ordinary read preferences

`find`, `aggregate`, `count`, `distinct` and `getMore` validate all five
`$readPreference` modes, tags, hedging, maximum staleness and the internal
pretargeted flag. Validation preserves original BSON order, duplicate fields,
null/undefined values and numeric conversions. API validation precedes routing
metadata; routing metadata precedes command-specific parsing. Invalid cursor
continuations preserve the cursor for a later valid request.

This is standalone option validation. Replica selection, tag-based routing,
hedged execution and enforcement of replica staleness require the replicated
server work that remains pending. Evidence and exact executable hashes are in
`tests/mongodb/read_preference_observations_provenance.json`.


## Wire compression

The listener accepts OP_COMPRESSED with Snappy, zlib and Zstandard, and replies
using the incoming request's compressor. Ordinary messages still receive ordinary
replies. Handshake offers are connection-local: supported names preserve order
and duplicates, omitted/null offers retain the prior selection, and an empty
array clears it. Unsupported names are ignored. Invalid offers return an error
without changing that connection's selection.

The compression helper bounds input and output lengths before allocation and
checks the exact decompressed result size. It calls installed native libraries
through a small C ABI crate; the adapter continues to forbid unsafe Rust.
Building requires pkg-config entries for zlib >= 1.2.11, Snappy >= 1.1.7 and
libzstd >= 1.4.0. The existing container provides them; no packages were installed
for this increment. Checksums cover the reconstructed OP_MSG, and unacknowledged
writes retain their no-reply behavior. Compressed legacy handshake/error replies
use their reference flags and error shapes.

Validation includes all three codecs, 48 MB message boundaries, maximum-size
stored BSON documents, document sequences, mixed-codec cursor continuation and
actual PyMongo/Node zlib frame captures. Evidence is indexed in
`tests/mongodb/compression_observations_provenance.json`.

Compression remains partial pending configuration, metrics, exhaustive protocol
and resource/concurrency audits. All 606 damaged-payload comparisons now pass,
including the 28 malformed-name cases formerly excluded from passing counts.
`compression_parser_gaps.json` is empty; retained captures preserve the earlier
differences and their resolution. Authentication, TLS, replicated topology and full support
remain unfinished.


## BSON structure and wire errors

The listener validates BSON structure before decoding owned values. The validator
uses a fixed nesting stack and bounds every read by the actual outer document.
Nested declared lengths never control reads or allocation. Invalid BSON returns
the reference error code, byte-preserving field context and connection behavior.
Malformed bodies take precedence over later section and checksum errors. Sequence
syntax, duplicate sequence names, missing bodies, security-token sections and
legacy error conversion have captured reference coverage.

Command bodies allow 16 MiB plus 32 KiB; sequence documents and converted legacy
commands allow 16 MiB plus 16 KiB. A comment's internal BSON object has the latter
limit even when its enclosing command fits. The comment check currently covers
ping, hello and find, after the observed argument-validation phases.

This increment adds 750 passing wire comparisons and resolves 91 previously
recorded corruption cases. The 606-case corpus checks transport failures and
compressed/plain equivalence wherever decompression succeeds. The remaining
28 malformed-name cases were resolved by the raw field-name increment below;
`compression_parser_gaps.json` is now empty. The six accepted legacy-value cases formerly listed in
`wire_bson_pending.json` now pass. The list is empty, and the native structural
fixture includes all 390 captured histories.

Evidence is indexed in `tests/mongodb/wire_bson_observations_provenance.json`.
Duplicate-field behavior, dotted document-sequence collisions, other commands'
comment limits and the broader protocol audit remain unfinished. Raw field-name
coverage is described below.
These checks do not establish complete BSON or MongoDB compatibility.


## Legacy BSON payloads and index upgrades

The server codec preserves non-UTF-8 JavaScript, symbols, regex patterns and
options, CodeWScope code and DBPointer namespaces. It also retains old binary
subtype 2 payloads with missing or inconsistent inner lengths. These values keep
their original BSON types and bytes through storage and replies. The vendored
BSON type exposes them as `RawLegacy`; its generic Serde serializers reject
them, so server paths use the byte-preserving codec.

Matching, comparison, indexing, expression type/size checks and regex validation
have captured reference coverage. Classic DBPointer comparison uses namespace
length and ObjectId, while BSON predicates and native expression comparison also
compare namespace bytes. Raw regex validation preserves error bytes and the
distinct classic/native error phases. Expression limits account for raw values
and nested JavaScript scopes.

Index format 2 includes old binary's complete payload. Startup upgrades format 1
identifier and secondary entries in bounded transactions before serving clients.
It preserves record data, tree links and multikey ordinals, and resumes from a
durable marker after interruption. Older adapter binaries cannot open format 2
indexes. The migration has rollback/interruption coverage and an actual old-to-new
binary test covering nested identifiers, compound/multikey indexes and large keys.

This increment registers 4,020 legacy-value comparisons and resolves the six
excluded structural cases. Validation passes 276 Rust tests, strict Clippy/build,
17,374 distinct targeted Python checks, 992 upgrade comparisons and all 68 Node
scenarios. Of the upgrade comparisons, 244 establish the old binary baseline and
748 exercise the final binary. Evidence is indexed in
`tests/mongodb/legacy_bson_observations_provenance.json`.

Duplicate fields, broader legacy-value operator behavior and the remaining
protocol audit are unfinished. This is partial MongoDB compatibility.


## Raw BSON field names

The server preserves field names as bytes through decoding, storage, query and
update paths, expressions, projections, sorting, index keys and catalog metadata.
Invalid UTF-8 names remain distinct from each other and from U+FFFD. The vendored
BSON document uses `FieldName` keys with explicit UTF-8 conversion. Its generic
Serde codec still rejects invalid UTF-8 keys; server paths use the server codec.

The registered suite adds 678 reference histories covering raw names, dotted
paths, variable names, literal field operations, nested arrays, pipeline updates,
distinct values and indexes. It compares user BSON as exact bytes. All pass,
and all 28 previously excluded corruption histories now pass. Four native tests
cover codec and spill preservation, query/projection/expression identity,
secondary keys, and storage/index metadata across reopen and a later update.

Validation passes 280 Rust tests, formatting, strict Clippy/build, 29,628 distinct
targeted Python checks and 68 Node driver scenarios. A separate 120-case command
group initially exposed 24 existing `planCacheClear` session mismatches, excluded
from that checkpoint's passing total. The update below resolves them. Evidence
and failed attempts are indexed in
`tests/mongodb/raw_field_name_observations_provenance.json`.

These checks do not establish complete raw-name or BSON compatibility. The
remaining work includes byte-exact diagnostics in other parsers, duplicate
fields, automatic index names, dotted sequence collisions, other commands'
comment limits, and the broader protocol and operator audits. Authentication,
replication and distributed execution also remain unfinished.


## Plan-cache commands with sessions

`planCacheClear` now accepts ordinary explicit and implicit driver sessions after
shared session validation. The command no longer rejects metadata that the
dispatcher has already validated and attached. Invalid session IDs and standalone
transaction requests retain their reference errors. Null transaction fields have
the same behavior as omitted fields. Session activity persists even when later
namespace, query or option validation fails, matching the reference phases.

The new suite adds 312 metadata/error-order cases and 24 activity checks. All pass,
along with the formerly failing 120-case search-metadata command group, 665 cache
validation cases and 240 cache/cursor lifetime cases. Node coverage exercises
implicit and explicit sessions on cache-clear commands. Validation passes 280
Rust tests, formatting, strict Clippy/build, 11,723 distinct targeted Python checks
and all 68 Node scenarios. Evidence is indexed in
`tests/mongodb/plan_cache_session_observations_provenance.json`.

Plan-cache support remains partial. The update below adds deadlines and ordered
metadata parsing. Nonbinary collations, complete plan families, replicated
transactions and distributed cache administration remain unfinished.


## Plan-cache deadlines and ordered metadata

`planCacheClear` now honors positive `maxTimeMS` budgets, including time spent
waiting for the storage gate. An expired request leaves the plan cache intact.
Generic metadata follows MongoDB's validation order and duplicate-field rules;
the command's own options use their first occurrence. The wire decoder retains
those fields for command parsing. Clock metadata, read preferences, nested
concerns, help requests and error precedence are covered by reference cases.

All 1,536 new cases pass: 342 deadline, 814 generic metadata and 380 duplicate-field
histories. The previous binary differed on 1,114 cases, including 380 connection
closures. Validation passes 281 Rust tests, formatting, strict Clippy/build,
13,115 distinct targeted Python checks and all 68 Node scenarios. Existing
cache/cursor lifetime cases and the explicit-session driver check now exercise
positive deadlines. Evidence is indexed in
`tests/mongodb/plan_cache_metadata_observations_provenance.json`.

This coverage does not complete the command. Nested query duplicates, remaining
generic options, namespaces, comment bounds, nonbinary collation, plan families,
resource limits, replicated transactions and distributed execution remain under
audit. The full-suite expectation is 1,227,948 Python checks including 24 safety
checks and 68 Node scenarios; it is not a full-suite pass.


## Plan-cache namespace validation

`planCacheClear` now validates database names and collection prefixes after
session validation and before help or run-time options. Empty collection names
are rejected later, matching MongoDB's error order. Names with a leading dot or
embedded null return the reference diagnostic, including when both are present.
Cache lookups for database names containing `$` return no entry; those names
cannot be created through the catalog writer.

All 1,116 new namespace histories pass, resolving 135 baseline differences.
Validation passes 281 Rust tests, formatting, strict Clippy/build, 13,991 distinct
targeted Python checks and 68 Node scenarios. Evidence is indexed in
`tests/mongodb/plan_cache_namespace_observations_provenance.json`. The full-suite
expectation is now 1,229,064 Python checks including 24 safety checks and 68 Node
scenarios, not a full-suite pass. Arbitrary-byte namespace handling, nested query
duplicates, comment bounds, nonbinary collations, complete plan families,
security, replication and distributed execution remain unfinished.


## Regex UTF-8 matching

Regex expressions validate a valid UTF-8 subject once before iterating over its
matches. A small patch to the pinned pcre2 0.2.11 Rust wrapper accepts `&str` and
checks the starting character boundary before using `PCRE2_NO_UTF_CHECK`.
Malformed strings and offsets inside a character retain the checked byte path.
The native PCRE2 10.40 library and Unicode matching rules remain unchanged.
Execution errors now include the reference operator-specific diagnostics, and
captures that split a UTF-8 character return the reference boundary error.

All 1,740 new literal/stored string histories pass, resolving 1,044 existing
error-message differences. Validation passes 307 Rust tests, formatting, strict
Clippy/build, 102,679 distinct targeted Python checks and 68 Node scenarios.
The Rust count includes 26 vendored wrapper tests, two of them new. A focused
wrapper benchmark measured 96,000 Unicode matches at 11.36 seconds with repeated
validation and 18.26 milliseconds with validation skipped after checking the
subject. Match counts and capture checksums agree. This is a wrapper benchmark,
not an end-to-end server throughput result.

Evidence is indexed in `tests/mongodb/regex_utf8_observations_provenance.json`.
The 60-case large-subject reference sweep and 36 capture-limit cases now pass
against this exact regex candidate, bringing its distinct targeted total to
102,775. The deferred comparison verifies all captured case and cursor-trace
arrays, retaining BSON result bytes and error phase/code/name. These 96 checks
validate the regex binary recorded in its provenance, not later binaries. Full-suite
expectations become 1,230,804 Python checks including 24 safety checks and 68 Node
scenarios; this is not a full-suite pass. Complete error, resource, optimizer,
security and distributed compatibility audits remain open.


## Client connection address

`whatsmyuri` returns the remote address of the active TCP connection. It uses
the connection registry, so repeated calls on one socket return the same address
and separate clients receive their own addresses. Ordered generic fields, help,
Stable API rejection, session attachment, concerns and document-sequence errors
follow the captured MongoDB 8.0.38 behavior. Direct embedded calls without a
network connection return an internal error because no remote address exists.

Validation passes 537 command cases, 144 persistent/checksummed/compressed wire
histories and 14 session-activity histories. Successful address replies are
checked against the socket before their ephemeral port is normalized. The full
registered session suite passes 10,923 checks. Including protocol checks and
excluding overlap gives 10,937 distinct targeted Python passes. All 309 Rust
tests, formatting, strict Clippy/build and 68 Node scenarios pass.

Evidence is indexed in `tests/mongodb/whatsmyuri_observations_provenance.json`.
Full-suite expectations become 1,231,499 Python checks including 24 safety checks
and 68 Node scenarios, not a full-suite pass. IPv6 transport, broader generic
options, resource/concurrency audits, security and distributed deployments remain
open. The command remains partial in the compatibility inventory.


## Find explanations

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

This initial checkpoint covered find only. Later checkpoints add index
and trial plans and explain for other commands. Full nested-option/raw-BSON,
namespace, UUID, query normalization, resource, cancellation and concurrency
audits remain open. Hashes, server metadata and detailed works/yield/spill metrics
are unfinished. `explain` remains partial. Full-suite expectations are 1,233,925
Python checks including 24 safety checks and 69 Node scenarios; this is not a
full-suite pass.


## Blocking-sort explanations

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


## Equivalent point-query explanations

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


## Identifier scan explanations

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


## Write-expression error order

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


## Aggregate equality cursor exhaustion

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


## Command discovery

`listCommands` reports canonical commands with handlers in this standalone
endpoint, including `isMaster` and discovery itself. With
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


## Equality joins and foreign pipelines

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
cases outside this ordered-index matrix. The later geospatial checkpoint
adds geographic predicates to partial filters. Nonbinary collation remains open.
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
explain output or MongoDB 8.0 compatibility. The later hashed and geographic
index checkpoints cover additional index definitions and geographic predicates.
Nonbinary collation remains open.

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


## Wildcard indexes with binary collation

[Wildcard indexes](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/)
support `$**`, a path such as `attributes.$**`, ascending or descending
directions, compound terms and inclusion or exclusion projections.
The storage layer adds an ascending path column before the value.
It omits `_id` by default, de-duplicates repeated values within a document
and preserves array path history independently of live document keys.
The history is transactional, survives deletion and resets on rebuild.

The planner expands eligible predicates into path and value bounds.
An existence check can scan the path and its descendants. Unsupported
whole-index hints return a planning error. The read tests cover explicit
and automatic plans, counts, sorted results, `returnKey` and cursor batches.
Index definitions, projected writes and counts have 1,713 replay cases.
Queries have 2,115 more. Both suites run on the in-memory and durable stores.
Incompatible catalog modifications are rejected before publication.

Additional explain plans, cache behavior, high-cardinality and deeply
nested paths, prepared uniqueness, other index combinations and nonbinary
collation still require testing. See the
[documented restrictions](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/reference/restrictions/).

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
identifier order. Full natural-order build diagnostics remain pending. The
48 English-locale definition probes excluded from this historical run now
participate in the live comparison. Full hashed explain output, broader planner
and concurrent-build behavior, other index families and complete MongoDB 8.0
support remain open. The command inventory stays at 40 partial and 120 pending.

The full runner expects 2,020,865 Python checks including 24 reference-abort
safety checks, plus 94 Node scenarios. These are registered expectations, not a
completed full-suite result. Exact source and executable hashes, raw captures,
retained failures and validation records are recorded in
`tests/mongodb/index_hashed_provenance.json`.
