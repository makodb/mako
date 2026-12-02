# Replica test listener ports

The combined gate at `426f4c059` passed all 300 RocksDB native SQL histories.
The following replica suite failed while restarting the old leader in
`sql_acknowledged_rows_indexes_and_catalog_survive_leader_replacement`.
Its SRPC listener reported `AddressInUse` for `127.0.0.1:41002`. The new leader
had already verified the acknowledged table rows, secondary index and schema.

The original history, logs and pre-run executable remain preserved. One replay
of that exact executable passed in 10.22 seconds. The failed run did not capture
the socket owner, so the replay does not establish the original collision's cause.

The fixture selected listener ports from 41000 through 63999. The container's
kernel ephemeral range is 32768 through 60999. During a killed peer's downtime,
the kernel can assign a vacant port from that overlap to an outgoing connection.
The fixture now reads the actual ephemeral range and excludes it from listener
selection. It also writes the range and selected endpoints to `ports.json` in
each history. This changes test setup only; it does not change runtime networking
or the host's kernel configuration.

All eight replica histories pass in fresh processes on each Mako engine, with
strict Clippy for the replica target. The qualification freezes 955 input files;
only `sql/mako-sql/tests/replication.rs` differs from the failed combined run.
The exact executables were archived before execution.

Build-volume evidence:

- `sql-combined-capacity-rocksdb-failed-02.json` preserves the original failure.
- `sql-combined-rocksdb-native-qualified-02.json` records the completed 300-case
  native subgate and its exact executable.
- `sql-replica-bind-history-02.json` records an unchanged archive of the failed
  history, including all 78 file hashes.
- `sql-replica-port-replay-01.json` records the unchanged replay and socket-state
  observations taken during that replay.
- `sql-replica-ports-qualified-01.json` records both engines' eight passing
  replica histories, strict Clippy, input hashes and executable archives.

The continuation retains the completed RocksDB native subgate and both replica
suites, runs all 300 Masstree native histories, and finishes the distributed,
differential, KV and strict SQL Clippy checks. The aggregate record is
`sql-combined-capacity-qualified-04.json`.

The Masstree distributed run first failed in
`sql_multi_owner_lost_commit_resolves_once_and_keeps_connection_fenced`.
After resolving the original Commit, a read returned Busy with
`Transport: local participant deadline elapsed`. The original fixture and exact
executable are preserved in `sql-distributed-deadline-preserved-01.json`.
One unchanged diagnostic replay passed in 22.48 seconds, recorded in
`sql-distributed-deadline-replay-01.json`. The cause remains unresolved; the
aggregate includes this failure and replay rather than claiming a clean run.

The subsequent attachment corpus passes 159 cases with one existing
materialized-view capability skip on each engine. Both engines also pass two
runner tests, strict Clippy and the production dependency check. Its 995 frozen
inputs and exact binaries are recorded in `sql-attachment-corpus-qualified-04.json`.
The native C binding and broader compatibility gates remain separate work.
