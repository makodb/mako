# SlateDB as Mako's S3 storage engine

Feasibility check on 2026-12-26 against Mako `a265ba514e` and the unmodified
[SlateDB 0.18.1 release](https://github.com/slatedb/slatedb/releases/tag/v0.18.1).

**Deferred alternative.** The [selected S3 design](../../architecture/rocksdb-s3.md)
keeps upstream RocksDB and extracts a filesystem adapter. This experiment
records what a SlateDB alternative would require. If revisited, compare one
SlateDB writer per shard alongside the current store using the same committed
LocalLog or Raft journal.

## What the experiment established

A standalone Rust process used SlateDB's AWS client against Moto 5.2.7 on
loopback. The probe used Rust 1.97.1, Tokio, the `aws`, `lz4` and `wal_disable`
crate features with default features off, and explicit LZ4 compression.
Each case used its own object prefix. The reader opened a fresh directory in
a new process with only the object store and the saved checkpoint ID.

1. Write an atomic batch containing a synthetic shard ID, term and index 100,
   two rows, a historical version and a prepared transaction marker. Create a
   [checkpoint covering all prior writes](https://github.com/slatedb/slatedb/blob/v0.18.1/slatedb/src/checkpoint.rs#L113-L146).
2. Write index 101, an overwrite, a delete, a tombstone record and a completion
   marker in one batch. Verify the writer sees the new state, then exit without
   closing the database. Vary the durability wait as shown below.
3. In a fresh process, open a pinned reader for the checkpoint and a writer for
   the latest state. Check all fields and scan the row prefix in both directions.

| Condition at exit | Pinned reader | Fresh writer | After replay if needed |
| --- | --- | --- | --- |
| Default WAL, waited for `await_durable()` | 100 | 101 | 101 |
| WAL enabled, automatic flush suppressed, no durability wait | 100 | 100 | 101 |
| WAL disabled, no second memtable flush | 100 | 100 | 101 |

The last two cases reapplied a synthetic batch and created a new checkpoint.
The original checkpoint still returned the old rows and marker. A separate
1 MiB key with a repeating 16 MiB value and a history-sized key slightly
above 2 MiB also round-tripped. Those probe sizes exercise
[Mako's limits](../../../crates/sto-core/src/limits.rs) and
[escaped history keys](../../../crates/sto-rocksdb/src/history.rs#L17-L41).

All three runs rejected a stale expected writer epoch. A new writer claimed
epoch 3 from epoch 2. The previous writer detected the change on explicit
manifest refresh. This exercises [SlateDB fencing](https://github.com/slatedb/slatedb/blob/v0.18.1/slatedb/src/db/builder.rs#L240-L248).
Raft leadership changes, real transaction records, workload performance and
AWS S3 were outside this standalone experiment.

## Integration considerations if revisited

- Start at [the optional backing store](../../../crates/mako-runtime/src/node.rs#L579-L599)
  for full Masstree. The [persistent application contract](../../../crates/mako-storage-api/src/lib.rs#L160-L222)
  expects successful batches to be recoverable. A SlateDB write handle alone
  signals memory visibility. Track the durable position separately, limit lag
  and keep network waits outside the apply lock.
- Use table and metadata prefixes in one ordered keyspace. Preserve HLC history,
  receipts and replay identities. Import existing data logically. Native
  RocksDB directories and checkpoints remain on the RocksDB path.
- Save the shard history, term and applied index in the same batch as the
  state. Pin and verify a checkpoint at the required position before releasing
  journal history. A [checkpoint](https://slatedb.io/docs/design/checkpoints/)
  depends on its backing objects. Map replica recovery and garbage collection
  to those references explicitly.
- Coordinate the sole writer with Raft. A replica must never install an image
  [ahead of its committed position](../../../crates/mako-runtime/src/log.rs#L683-L693).
  Test leadership change, delayed publication, prepared transaction recovery
  and a cluster-wide restore before adoption.
- Evaluate a direct SlateDB transaction adapter separately if the working
  dataset must exceed RAM. Budget for cold-read latency and SlateDB's
  [storage-format compatibility window](https://slatedb.io/docs/operations/compatibility/).
