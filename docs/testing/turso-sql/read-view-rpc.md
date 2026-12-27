# Retained snapshot ownership in the shard service

The shard service now exports and serves immutable read handles separately from
its transaction lanes. An export comes from an already captured, unmodified
participant. The attempt caches its handle ID; repeated exports renew that same
handle and cannot recapture an expired snapshot. A handle contains the physical
owner, server incarnation and a serial that is never recycled within that
incarnation.

The registry holds the physical snapshot and a clone of the original
`Protection`. Protection clones share the same epoch pin, commit permit and
captured routing view. Cloning after a cut performs no new admission. Finishing
a transaction or releasing its quarantine removes only that owner's reference;
the reader continues to hold the old pin.

An export remains pending until its exact originating participant has completed
physical installation or cleanup. A saved decision alone is insufficient.
Completion preserves the base snapshot, so later reads exclude the exporting
transaction's own committed effects. The client will overlay those effects.
Losing a read lease cannot change a known transaction outcome: the 2PC completion
reply still reports that outcome. A client must check every retained handle
before exposing the assembled view and distinguish a committed write with a
lost reader from an aborted write.

## Requests and lifetime

New action, value, message and reply variants append to the v2 wire format.
Existing discriminants stay fixed. A separate request supports check, point
read, bounded scan, renewal and close. Reads check the original authority,
route and native snapshot lifetime before and after storage access. Replies
are bounded by the existing RPC byte limit; scans allow at most 4,096 rows.

Leases last 30 seconds. Existing participant heartbeats renew pending exported
views; after completion, separate renewals keep them alive. Reads themselves
do not renew. The owned shard control loop sweeps the bounded registry on both
busy and idle iterations, including its 100-millisecond idle timeout. It creates
no thread per reader. Shutdown clears registry ownership without recycling IDs.

Read-handle requests use their retained authority and do not restore transaction
lanes or choose a replacement leader. Exact close remains available after an
owner is fenced, because releasing a reader reference cannot release an
unresolved transaction's separate protection. A foreign or delayed close cannot
release a different handle. In-flight reads keep their own payload reference
until completion.

## Qualification

The four new native cases exercise shared protection and the actual SRPC read
messages. They cover:

- Original epoch ownership after transaction quarantine is released, cloning
  after a cut, and shared fencing across references.
- Pending reads before physical completion, idempotent completion, old values
  and ordered scans after commit and transaction-lane reuse, and last-reader
  release of the original epoch.
- Renewal of a pending export through participant heartbeat, retained reads
  after abort, and idle expiry releasing the pin without another RPC.
- Refusal of reads/renewal after fencing, refusal of a foreign close, and exact
  close releasing the reader while authority is unavailable.

The SRPC fixture uses real Rocks storage and the common participant/2PC service
with a memory decision log. It qualifies server behavior; replicated authority
loss and multi-shard client activation still require distributed histories.
The test-only clock offset accelerates expiry while retaining the production
30-second lease rules and monotone sampling under the registry mutex. It is
absent from ordinary builds.

The fixed production source passed all 88 upper stages in 225.449 seconds under
the unchanged 300-second limit. This includes 199 distributed STO, 36 workspace
and 30 sharding tests, 61 protocol proof obligations, and all negative controls.
The core additions cover authority checks during pending renewal, shutdown
without serial reuse, and appended wire discriminants and request bounds.

The native runs passed all four new cases, 28 KV histories, 30 Rocks API cases
and six optional Masstree regressions in fresh processes. Masstree's retained
snapshot capability remains unsupported. Strict runtime-library Clippy passed;
dependency warnings remain unchanged. The eight production executables passed
the Rocks-only dependency and symbol audit. Formatting and `git diff --check`
passed. The initial Clippy failure and all other logs are preserved.

The upper report is
`mako-upper/upper/runs/20261129T105729-hki7mx4t/report.json`. All 321 recorded
source hashes and both new Rust file hashes matched after the run. Removing an
unused test-only import afterward changed only `read_view_tests.rs`; the four
native cases passed again against that final test source. Production source
was unchanged. Logs remain under `/var/tmp/mako-turso-sql-build`, with relative
paths and hashes in [read-view-rpc-logs.sha256](read-view-rpc-logs.sha256).

Commands used Rust 1.97.1 in the build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features rocksdb-engine --lib --case <case>
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-runtime \
  --no-default-features --features rocksdb-engine --lib --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Client integration next

The shared KV API and SQL adapter do not call these new requests yet. Add an
owned client handle with fixed participant endpoints, original routing protection
and a pending/ready/failed state shared with its source transaction. Require
successful completion of every participant before activation. Unknown completion
must invalidate the tentative handle and preserve the transaction identity.
Partial export failure must close already accepted handles without replacing
the original transaction cleanup path.

Cache one shared client handle per attempt so repeated requests cannot create
independent owners that close each other's leases. Renew busy and idle readers,
bound close/cleanup time, preserve Mako runtime ownership, and expose the original
base plus known committed effects through staged and queued sessions. Qualify
durable multi-shard completion, lost replies, owner failure, migration and later
write upgrades before using this in Turso. The generation-counter caveat in
[read-lease.md](read-lease.md) still applies.
