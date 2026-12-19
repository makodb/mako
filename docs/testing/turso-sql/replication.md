# SQL replication and original outcome recovery

Four SQL histories now run against three separate application/replica processes
on both RocksDB and Masstree. Each process uses the shared `RuntimeBackend`
directly. The fixture has one logical data owner with a three-member Raft group.
It does not yet qualify transactions across multiple data owners.

- Acknowledged rows, a unique index and catalog changes survive leader death.
  The replacement leader accepts a new write, and the restarted replica catches
  up to the committed prefix.
- A leader dies with a journal-header transition suspended at its result row,
  joined private rows and private schema. The successor retains the earlier
  header and committed data without publishing those private effects.
- A committed header/row/schema transaction loses its reply. The original SQL
  connection remains fenced. After leader replacement, resolving the same
  transaction ID twice returns Commit without replaying the SQL body. Fresh
  writes do not change that original outcome.
- An idle WAL connection stays alive on an isolated former leader. Queries
  during isolation return no rows and capture no replacement transaction.
  After the node observes the new term and catches up, repeated SQL and PRAGMA
  requests remain fenced with the original connection source ID. A fresh
  serving connection sees all acknowledged rows.

The partition history initially made an incorrect assertion: it required the
completed connection source ID on the first failed query during isolation.
The old node can still observe its old local term. A fresh data transaction
then fails quorum admission with `TryAgain`/`SQLITE_BUSY` before a transaction
body or session starts, so that failure has no new outcome ID. Once the new
term is observed, the original connection membership fails permanently with
its source ID. Both failed fixtures and the corrected passing history are
preserved. No production authority or lease behavior changed in this checkpoint.
The only runtime additions expose existing Raft isolation under `test-hooks`.

One local SQL test adds three histories joining a header transition, rows and
schema through commit, rollback and interruption. The SQLite 3.50.4 oracle
confirms the same outcomes. Its transition inventory now has 99 histories in
12 passing groups.

Both engines pass the local test, all five replication target cases including
the child-process entry point, and all three production cases with test hooks
disabled. Strict SQL Clippy passes in both configurations. Runtime/shared-KV
hook-enabled Clippy also passes, and production dependency graphs exclude
`test-hooks`. CI's adapter stage includes the replication target.

The frozen implementation tree is
`6adcc4a35420efa4daf46c9173da5ee1bb823bd8` over
`322772434ec2c7fd7c671ee7560253ea2c83ea78`. Turso remains at patched tree
`031524f8981e909bab945e17e7641671f697f5a8`, with 19 patches over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Final source hashes match the
qualification inputs. The [63-artifact manifest](replication-logs.sha256)
records inputs, source copies, commands, results and failed-fixture hashes
under `/var/tmp/mako-turso-sql-build`.

The preceding [journal-options qualification](journal-options.md) covers the
full SQL/KV/CLI, upper and Turso model/core/corpus runs. Those gates were not
repeated for these test-only changes. Multi-owner SQL transactions and range
migration are next. Prepared crash points, active cursor partitions,
distributed cancellation, complete compatibility and sanitizer qualification
remain open.

## Removing a voter during an indexed scan

Two new histories use the public shared KV membership operation with a
three-voter Raft group. Both begin an explicit SQL transaction, insert an
indexed row and create and populate a table. An ordered scan over the
unique index returns the new row. While the cursor is suspended, the
leader requests removal of a follower using the original term and
membership index. The fixture checks the applied membership before
stopping that follower. The original cursor must return exactly the
remaining row with the transaction still active.

One history commits and the other rolls back. The fixture kills both
survivors and starts them from their durable directories with the original
three-peer configuration. Each must recover the same two voters and
removed replica, and reach the saved commit index. The new leader checks
the index and marker table against the SQL outcome, runs integrity checks
and accepts a later indexed write. The membership change survives both
SQL outcomes.

The first concurrent Masstree run failed to bind port 61002 during startup.
The concurrent RocksDB histories passed. The revised replica fixture keeps
a UDP socket on each selected port while the TCP listeners restart, using
the convention of the distributed tests. This coordinates cooperating
fixtures. Other applications can still bind TCP independently. The
concurrent rerun used 61000–61005 and 61006–61011, outside the system
ephemeral range. Both histories passed on each engine.

The [evidence manifest](replica-membership-logs.sha256) covers the initial
failure, focused histories, both full runs, binaries and strict Clippy.
Set `MAKO_SQL_KEEP_REPLICA_FIXTURES=1` to keep successful replica directories
and command logs. Run the following inside the development container with
the native link environment, once per value of `MAKO_KV_HISTORY_ENGINE`
(`rocksdb` and `masstree`).

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine \
    --test replication --test distributed
```

| Target | SQL histories per engine | Child process entry tests per engine |
| --- | ---: | ---: |
| Replication | 9 | 1 |
| Distributed | 15 | 1 |

All 26 tests per engine passed in fresh processes. The combined run
covers earlier leader loss, catalog recovery, migration and participant
faults. This checkpoint exercises removal of a follower in a single
replicated shard.

## Learner promotion during an index scan

Two further histories exercise commit and rollback with three initial
voters and a fourth endpoint. The fourth process starts only after
the leader has inserted a row, created a table and returned the first
row of an indexed scan inside a transaction.

The fixture adds replica 4 as a learner and checks that only the three
original voters can vote. It then requests promotion using the same
term and the applied index of the addition. A busy promotion can be
retried after checking membership. The fixture observes an uncertain
proposal without resubmitting it. All four focused histories observed
`LearnerNotCaughtUp` before promotion succeeded. Each observed the
four-voter configuration before draining the cursor and finishing SQL.

After stopping every process the fixture restarts only the two original
followers and the new voter. Electing a leader and serving writes requires
all three processes. Each must apply through the saved commit index and
recover the four voters, the promotion index and empty learner and
removal lists. The new leader checks the index, schema and table contents
against the transaction outcome, runs `PRAGMA integrity_check` and reads
a later write through the unique index.

On both RocksDB and Masstree, both focused histories and the complete
replication suite passed. The suite now contains 11 SQL histories and
one child process entry point. Formatting and strict Clippy checks passed
for the replication target. The [manifest](learner-promotion-logs.sha256)
covers source snapshots, commands, replies, binaries and test logs.

Run the preceding native command with `--test replication` alone to
repeat this suite. To select just the new histories, add both filters.

```sh
--case sql_learner_promotion_during_scan_survives_commit_and_restart \
--case sql_learner_promotion_during_scan_survives_rollback_and_restart
```

This tests one replicated owner. The [distributed histories](distributed.md#promoting-a-replica-of-the-index-owner)
also exercise manager-driven promotion on the remote index owner.

## Leader loss during an uncommitted promotion

These two histories start with three voters and one replicated SQL owner.
A statement holds a journal-mode change open while SQL inserts an indexed
row, creates and populates a table and changes the schema version. The
leader adds a fourth process as a learner during this transaction.

One history leaves the statement open. The other completes the write
and drops the commit reply. In the second history the connection must
report `UnknownCommit` and refuse another write with the same transaction
ID. Both histories wait for the two followers and the learner to apply
through the leader's saved commit index.

The fixture then isolates both voting followers from Raft traffic.
The learner stays connected to the leader. A promotion must reach
proposal admission and return an uncertain outcome after the 150 ms
deadline. A refusal for a lagging learner alone cannot pass this check.
The fixture checks that the committed membership still lists the learner,
kills the leader and reconnects the two voters.

The replacement must confirm authority in a higher term with the same
membership index. It rejects the old term with `NotLeader`. Before a
fresh promotion, the SQL checks require either two Commit resolutions
of the original ID and exactly one copy of the changes, or the original
header, index and catalog with no private writes.

The replacement promotes the learner under its new term and inserts
a new row. The test restarts only the three surviving processes, so the
promoted voter is necessary for quorum. Each must recover the promotion
index and apply through the new row. The checks cover the unique index,
integrity, a third resolution of the lost reply and reuse of the private
row and table names in the other history.

Run in the prepared native build container with `MAKO_KV_HISTORY_ENGINE`
set to `rocksdb` and then `masstree`. Omit the filters for the full suite.

```sh
python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
    --package mako-sql --features test-hooks,masstree-engine --test replication \
    --case sql_pending_promotion_preserves_lost_commit_after_failover \
    --case sql_pending_promotion_discards_private_write_after_failover
```

Both focused histories and the full replication suite passed on both
engines. The suite includes 13 SQL tests covering 16 cluster
histories and the child process entry.
Formatting and strict Clippy passed for the replication target. The
[manifest](pending-promotion-logs.sha256) identifies the commands, logs,
binaries, source snapshots and replica request and reply histories.
