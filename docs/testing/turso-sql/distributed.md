# SQL across data owners and range migration

Four SQL histories run with two durable owners in separate processes and a
third process for the migration manager. SQL processors on both owners use
the public shared KV interface. The SQL component has no production dependency
on the RocksDB facade or sharding controls. A development-only sharding
dependency supplies typed administrative requests and route observations.

The table/index history seeds 128 rows and moves every index object to owner 1,
while table objects remain on owner 0. It checks actual object routes before
committing row, index and catalog changes. Full rollback removes private rows
and schema. A failed multi-row unique insert removes the statement's earlier
row while preserving work performed before the statement. Table scans and
forced index scans agree in both directions. The history then moves part of
the existing index back to owner 0. Existing index nodes now occupy both
owners, and complete forward/reverse index traversal still agrees with the
table. Both SQL processors keep idle WAL connections through these moves and
observe subsequent writes. A fresh connection sees the same result.

The writer history starts row/index/schema changes before requesting migration.
It waits until new admission to the range is observably frozen and confirms
that migration is pending. The already admitted writer can commit its joined
changes. Migration then completes, and SQL processors on both owners see those
changes. The reader history holds an index cursor at its first row through the
same observable freeze. It finishes all 128 original rows before migration
completes. Neither history uses an arbitrary delay as evidence of drainage.

The lost-reply history commits row/index/schema changes spanning both owners,
then discards the commit reply. Resolving the original transaction ID twice
returns Commit without replay. Repeated use of the old SQL connection preserves
its original fence. Fresh connections see one committed marker and matching
row/index contents.

Both RocksDB and Masstree pass all five hook-enabled target cases, including
the child-process entry point, and all four production cases. Strict SQL
Clippy passes in both configurations, and production dependency graphs exclude
test hooks. CI's adapter stage now runs this target. No production behavior,
wire format, journal format or engine code changed.

The implementation tree is `e410f8bc4bddbbd797be7ed88892f9dd7b25e21d` over `fd1dc7b38c16f83bb801023b90eda555cdf2b7e0`.
Turso remains at patched tree `031524f8981e909bab945e17e7641671f697f5a8`, with
19 patches over upstream `a574b02af3fd637a620b62525c6b62250c887654`.
Final source hashes match the frozen inputs. The
[artifact manifest](distributed-logs.sha256) preserves sources, commands,
results and failed-fixture hashes under `/var/tmp/mako-turso-sql-build`.
The preceding [journal-options](journal-options.md) and
[replica recovery](replication.md) checkpoints retain the broader regression
results. Those full gates were not repeated for these test-only additions.

The initial multi-owner test exposed an unrelated compatibility gap. A unique
violation's Rust extended-code method returned 19, the general constraint code,
instead of 2067. Turso's default SQLite formatter discards the typed constraint
subtype. The failed fixture and source are preserved. The migration test now
checks primary code 19, exact message and rollback behavior; it does not claim
extended-code compatibility. Preserving typed errors in the SQL binding is the
next fix, with the SQLite 3.50.4 oracle as its reference.

This checkpoint does not close phase 5. Prepared transaction crash points,
migration restart, active cursor partitions, distributed cancellation and
attached databases remain open. Full SQLite compatibility and sanitizer
qualification also remain open.

## Local request diagnostics

A later combined qualification failed in
`sql_multi_owner_lost_commit_resolves_once_and_keeps_connection_fenced` on
Masstree. Resolving the lost reply twice returned Commit, and the original
connection stayed fenced. A subsequent table scan on a fresh connection
returned Busy with a local-participant transport deadline error. The original
history and binary remain preserved in
`sql-combined-capacity-masstree-failed-03.json` and
`sql-distributed-deadline-preserved-01.json`. An unchanged replay passed, but
did not establish a cause.

`LocalTransport` previously gave timeout and sender disconnection the same
error text. It now distinguishes them and reports the request action,
transaction ID and sequence when present, plus elapsed and requested wait
times. It retains the Transport error code and the existing timeout prefix.
The diagnostic context contains no request keys or values. Request dispatch,
the receive deadline and retry policy are unchanged.

Four runtime unit tests exercise real channels, including a late reply after
timeout, sender loss, received error preservation and transaction identity.
Strict runtime library Clippy passes with both engine features enabled.
The instrumented distributed executable passes the lost-commit history on
Masstree in 17.94 seconds and RocksDB in 26.57 seconds. Each process keeps its
database history; the runner samples thread state every ten seconds. The
environment denied kernel stack reads, while thread names, wait channels and
syscalls were available. These passing samples do not identify the cause of
the original failure.

`sql-local-call-runtime-qualified-01.json` records the diagnostics checks and
their 1,030 source inputs. `sql-local-deadline-native-observed-02.json` retains
the exact binary, both histories and process samples. Attempt 01 stopped
before compilation because Cargo rejected selecting runtime features through
the SQL workspace. Attempt 02 runs runtime unit tests through the component
workspace and distributed SQL through the SQL workspace, each with its own
locked dependencies. The rejected invocation is retained separately.

The [artifact manifest](local-request-diagnostics-logs.sha256) binds these
records and logs. This checkpoint adds diagnostics. The original timeout and
the remaining distributed recovery gates stay open.

## Destination restart during index migration

The SQL test moves the lower half of the unique index's node keys from
owner 0 to owner 1. The table, catalog and upper index keys stay on owner 0.
The destination skips advisory precopy and pauses during final copy after
journaling a prepared row. The test checks that the source is frozen and
the move is pending, kills only the destination, then restarts it from the
same data directory. The manager and source remain live.

The first Masstree attempt aborted with `NotFound` before the migration
decision. The RPC server starts listening before the migration worker
registers. A separate receiver test reproduced that response for an enabled
owner without a worker. An enqueue failure in this window now returns
`Retry`, so the manager can continue the same generation. The receiver
still rejects the wrong owner. Disabled owners keep their previous response.
Replies from the worker, including errors after enqueue, are unchanged.

The next attempt completed the move but the old WAL handle refused the
first integrity query with `Busy`. A further run established that the
fence identifies the original membership, which can differ from the most
recent transaction. The test now records the history of transaction IDs.
The first schema read after opening exports membership. Two attempted
reads through the old handle fail before any rows with that ID and no
new capture.

The original admin nonce must report success. The key set must match the
pre-crash snapshot and every key must route to the expected side of the
split. Both processors agree on table and index routing and admission.
Fresh connections read all 128 original rows, including a reverse scan
on the restarted processor. Integrity checks and covering index scans
agree with the table. Updating the first key and reusing it for a new
row leaves the expected two entries visible on both processors.

The runtime's seven migration cases passed in fresh processes. Two durable
migration cases each exercised five crash boundaries, covering preparation,
freeze, final copy, durable decision and cleanup. Strict Clippy passed on
the distributed target and runtime library. The source uses the verified
frontend from Mako commit `1396beebe`. Mainline remains at `a265ba514`.

All 12 distributed target cases per engine passed in fresh processes,
including the child entry point. The [manifest](split-index-restart-logs.sha256)
records the commands, source hashes, failed attempts and fixture inventory.
The inventory checks the restart marker, routes, all 128 reverse scan rows
and the two entries after the follow-up write. The seven runtime cases ran
before the SQL test began recording the full membership history.

## Losing an index owner during a scan

With the table on owner 0 and its unique index on owner 1, the reader
receives row 1 before owner 1 dies. The test checks every buffered ID and
key against the expected prefix. A further remote read must fail with
SQLite I/O error 10 before all 128 rows arrive. The connection reports
UnknownCommit during cleanup and retains the original transaction identity.

After restart the coordinator resolves Abort. The participant reports
Abort for the same ID with no prepared rows. The original handle refuses
a constant SELECT without a new transaction. A fresh reader obtains exactly
the 128 expected rows. The table, forward and reverse index scans and
integrity checks agree. A later update is visible on the restarted processor.

## Interrupting a reader and a writer

The same SQL sequence runs against the in-memory KV provider and against
a table and unique index on separate owners. Interrupting a SELECT after
its first row leaves the savepoint and previous changes available to commit.
Interrupting an UPDATE with RETURNING after its first row rolls back the
whole transaction, including earlier index and catalog changes. Reusing a
key on the original handle succeeds. Both processors agree on the entries
and absence of the discarded table.

All 16 interruption controls passed on pinned SQLite 3.50.4. For rapid
iteration in the build container, run
`SQL_BUILD_DIR=/build bash ci/sql.sh dev interrupt_index_reader`.
The focused model test took 0.03 seconds following a 2.58 second build.
All 153 SQL and C API component tests passed.

The first concurrent run lost its RocksDB manager before startup because
both fixtures selected TCP port 41002. Each distributed fixture now holds
a UDP socket for each chosen port to coordinate with other copies of this
test. The TCP probes still check listener availability. The fixtures read
the Linux ephemeral range and exclude it so outgoing connections cannot
take over a restart endpoint. This coordination only covers cooperating
test processes.

Both histories then passed in concurrent RocksDB and Masstree runs in
fresh processes with disjoint endpoints. Strict distributed Clippy passed.
These two tests extend the previous 12-case suite. The component run
preceded the port-only correction. The [manifest](cursor-owner-logs.sha256)
includes the failed startup, the oracle output and the retained fixture
inventory with endpoints, the recovered participant observation and rows.

## Attached catalogs on separate owners

The fixture configures two rollback-journal catalogs on one shared Mako
backend. It moves the entire attached namespace, including its metadata,
tables and indexes, to owner 1. Owner 0 keeps the main catalog. One explicit
transaction updates an indexed key and value in each catalog and creates
and populates two marker tables.

The coordinator journal must identify both participants. In the first
history the attached owner dies after registration and before prepare.
The original transaction resolves Abort. In the second history owner 0
has committed locally and the attached owner confirms prepared rows without
an outcome before it dies. The original transaction resolves Commit.

In both cases COMMIT loses its reply. SQL reports UnknownCommit and the
old connection remains fenced after resolution. The restarted participant
reports the original ID and expected decision. Fresh connections on both
processors compare table scans, index scans, integrity checks, marker
definitions and marker rows. A later update adds two to both values.
Resolving the original transaction again leaves that update intact. The
cross-catalog join returns (12, 22) after Abort and (13, 23) after Commit.

Both histories passed in fresh processes on RocksDB and Masstree. The
distributed target passed strict Clippy. The
[manifest](attached-restart-logs.sha256) records the guarded runs and
fixture inventory. It includes checks of the restarted processor's row
sets and transaction journal. These are targeted additions to the previous
distributed runs. A combined recovery run remains due before release.

## Promoting a replica of the index owner

Two histories exercise a manager and two Raft groups. Each starts with
one voter. The SQL processor on owner 0 creates a table and a unique
index, inserts 128 rows and moves the whole index to owner 1. The tests
check the routes before starting another transaction. That transaction
inserts row 129, creates a marker table and reads its own new row first
through the index.

While the scan is paused, the manager registers a learner for owner 1.
The original fixture started the learner before requesting promotion.
The current fixture submits the promotion while the learner is offline,
checks the pending receipt, then starts the learner with the original
voter as its bootstrap configuration. It checks the membership
index after both changes, the resulting voters and the unchanged membership
of owner 0. The original cursor then returns rows 1 through 128 exactly
once before the transaction commits or rolls back.

Both SQL processors must see row 129 only after commit. The coordinator
also checks the marker table, integrity and agreement between table
scans and forward, reverse and covering index scans. A later insert must
be visible through the remote index in both histories. The new voter must
apply through the leader's saved commit index with the new membership.

The focused runs passed on RocksDB and Masstree. The complete distributed
suite passed 18 entries per engine, including the child process entry.
Formatting and strict Clippy checks passed for the target. The [manifest](index-voter-logs.sha256)
records the source, binaries, logs, two manager membership transitions
and both replicas' replies. These histories cover quorum growth while
both leaders remain available. The [single-owner failure histories](replication.md#leader-loss-during-an-uncommitted-promotion)
cover leader loss after Raft admits a promotion. The following
history covers a pending manager request across multiple owners.

Use the native link environment inside the build container. Repeat for
each value of `MAKO_KV_HISTORY_ENGINE`, `rocksdb` and `masstree`. Omit
the two case filters for the full distributed target.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine --test distributed \
    --case sql_remote_index_promotion_during_scan_preserves_commit \
    --case sql_remote_index_promotion_during_scan_preserves_rollback
```

## Index leader loss with a pending promotion

This history runs the table and catalog on owner 0 and the unique
index on owner 1. The manager grows the index group from one voter
to three. The coordinator inserts row 129, creates and populates a
marker table and pauses a scan after the new row. The manager adds
replica 4 as a learner and accepts a promotion request before the
learner starts. The scan must deliver each remaining key in order.

The fixture drops the distributed commit reply and saves the transaction
ID from `UnknownCommit`. It kills the index leader and requires one of
the remaining two voters to serve in a higher term with the same
membership index. The coordinator must resolve Commit before the
learner starts. The original promotion receipt must still be pending.
After starting replica 4 the same request must complete with four
voters. All six membership changes preserve their client ID, sequence,
expected version and expected membership index through completion.
The table owner keeps its original group.

The old SQL connection must refuse a write and report the original
transaction ID. A new connection compares table and index scans,
checks integrity and reads the inserted row and marker. A new write
must succeed with the original index leader still down. Both SQL
processors check the results. Replica 4 must apply through the saved
commit index, including the new write.

Two early checks exposed mistakes in the test. The first tried to
resolve owner 0's transaction on owner 1. The second unwrapped a journal
read on a follower. Both engines rejected both operations. The final
test checks all three roles.

| Role | Required observation |
| --- | --- |
| Owner 0 coordinator | Resolve the original ID as Commit before and after promotion and after a later write |
| Replacement index leader | Reject coordinator resolution with InvalidArgument and report Commit in its participant record for the same ID |
| Promoted follower | Report the applied prefix and reject the journal lookup with TryAgain and no outcome |

The [manifest](index-leader-loss-logs.sha256) preserves the initial
RocksDB run, both failed checks on each engine, the corrected runs,
source snapshots, manager receipts and child commands and replies.
The focused history and the full distributed suite passed on RocksDB
and Masstree. Each suite includes 18 SQL tests and the child entry.
Formatting and strict Clippy passed for the target.

Run with the native link environment and each storage engine selected
through `MAKO_KV_HISTORY_ENGINE`. Omit the case filter for the suite.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine --test distributed \
    --case sql_lost_commit_survives_index_leader_loss_with_pending_promotion
```

The interruption here precedes admission of the promotion by Raft.
The [single-owner test](replication.md#leader-loss-during-an-uncommitted-promotion)
isolates voters after the learner has caught up and observes an
uncertain Raft proposal.
