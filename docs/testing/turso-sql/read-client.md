# Client ownership of completed read views

The shared KV contract can now export an owned read view before native writes.
Repeated exports from a session return the same shared owner. The original
transaction can finish and its lane can be reused while the reader keeps its
physical snapshots, captured routing view, epoch pin and authority permits.

An export begins pending and refuses reads. Its source transaction activates it
only after all participant completion acknowledgements, followed by checks and
renewals of every handle. A partial installation, a saved decision alone, or a
failed outer command reply cannot expose a replacement view. Unknown completion
permanently invalidates the reader even if later recovery confirms Commit.
Dropping an unfinished source session also invalidates its tentative export.

The retained physical base excludes the exporting transaction's own writes.
The SQL session must overlay known committed effects. This checkpoint exposes
the base through `mako_kv::ReadView`; staged/queued retention is the next change.

## Delivery and ownership

`Remotes` exports the already certified membership at its original endpoints.
Exports check owner, nonzero server incarnation and serial. Every read response
must echo the full handle. Reads never discover a new leader or open another
participant. Partial export failure closes known handles and leaves the original
transaction cleanup path responsible for its attempt. A lost export response
can leave an unknown handle only until its server lease expires.

One owned maintenance worker serves up to 128 exported readers per backend.
It holds weak references while idle and renews in bounded, fair rounds. The
reader itself keeps runtime and maintenance ownership alive after the backend
handle is dropped. Busy point reads and scans also renew all captured owners;
traffic to one shard cannot intentionally starve an unread shard. Under
unavailability or maintenance overload, a finite lease can expire and the
reader fails. Expiry never recaptures data.

Each RPC uses at most the original timeout, capped at ten seconds for retained
reads. Maintenance shares a deadline across owners. Last-owner close shares one
second across the complete set and attempts later owners even when an earlier
close fails. A missing close acknowledgement does not keep a client thread
indefinitely; the server's 30-second lease bounds abandoned ownership. In-flight
operations can hold their payload until that operation finishes.

Reads retain the original routing and authority. Ordered range results check
identity, row count, key/value sizes, bounds, strict order and the 32 MiB
collection budget. Invalid input and collection-budget refusal do not refresh
the snapshot. Authority or delivery failure permanently drops reader resources.
Releasing a reader never releases a separate unresolved transaction quarantine.

## Outcome distinction

If every participant confirms Commit but activation loses a read handle, the
runtime returns `CommittedFailure` without fencing the transaction as uncertain.
The KV API preserves that category and allows the completed lane to be reused.
Callers must never replay this write. `UnknownCommit` still retains the original
transaction ID, fences the lane until resolution, and invalidates its reader.
A known abort can preserve the original base even when commit reports conflict.

## Qualification

Eight new durable two-shard histories passed against Rocks:

- Export sharing, pending refusal, old rows after commit, lane reuse and last
  reader release of the original epoch pin.
- Original rows after explicit rollback and a conflicting commit's known abort.
- Permanent failure after source abandonment and after a lost outer commit reply
  is resolved as Commit.
- Idle and busy renewal beyond the 30-second lease, followed by permanent refusal
  after participant restart.
- Refusal while only the first participant has physically completed.
- Runtime and maintenance ownership after the backend handle is dropped.

A native runtime case also closes an exported handle before activation, commits
the write, checks `CommittedFailure`, verifies the client remains unfenced and
reads the committed value through the reused lane. Three transport-level cases
cover partial export cleanup, fixed endpoints, mismatched identity, invalid
membership and bounded close despite lost replies.

The fixed source passed all 89 upper stages in 222.163 seconds under the unchanged
300-second limit, including 202 protocol scenarios, 36 workspace and 30 sharding
tests, 61 production protocol proof obligations and all negative controls.
All 324 recorded source hashes and three new Rust file hashes matched afterward.
The report is `mako-upper/upper/runs/20261129T111830-xovdetgk/report.json`.

The broader native runs passed 36 KV histories, 30 Rocks API cases and six
optional Masstree regressions in fresh processes. Strict protocol, runtime and
KV library Clippy passed; existing dependency warnings remain. All eight
production executables passed the Rocks-only dependency and symbol audit.
Formatting of the new modules and affected native fixtures passed, as did
`git diff --check`.

A preliminary regression invocation overlapped another native suite and collided
on a test listener port. Its failure log and data were preserved; the sequential
rerun passed. An initial fixture compile error, incorrect Cargo feature selections
and a misspelled test selector are also preserved alongside corrected passing
runs. No production change was needed for these invocation failures.

Logs remain under `/var/tmp/mako-turso-sql-build`; relative paths and hashes are
in [read-client-logs.sha256](read-client-logs.sha256). Commands used Rust 1.97.1
inside the build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  -p mako-runtime --features mako-kv/rocksdb-engine --lib --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Remaining integration

Staged and queued sessions must retain this base and only their confirmed own
effects. Preserve operation outcome separately from reader availability, discard
current effects on known abort, and keep unknown identities without replay.
Reuse bounded cursor continuation and generation checks across completion.

Later write upgrades still need evidence that a fresh execution view equals the
retained base plus known own commits. A data generation advances once per native
publication batch, which may contain several transactions. Counting own commits
against that generation could hide another writer. Keep the requirement in
[read-lease.md](read-lease.md) open until a stronger publication certificate and
its histories are implemented. Distributed leader loss and live migration of
these completed handles also need qualification before SQL integration.
