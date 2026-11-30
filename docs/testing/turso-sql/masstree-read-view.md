# Masstree retained-view checkpoint

This is an implementation checkpoint with open integration and performance
failures. It does not close the two-engine SQL gate. The subsequent
[mainline HLC integration](hlc-mainline.md) records the merge qualification. The
[point-validation checkpoint](masstree-point-validation.md) fixes the missing-key
conflict and maximum-key scan bounds; writer contention remains open.

Masstree now implements participant capture/check, read-only sealing and owned
view export. Native rows retain values, original OCC versions and distributed
metadata behind a physical publication cut. A Rust registry bounds live cuts,
tracks physical writer ownership and prevents capture during installation.
Unknown release fences the domain. Exported reads use one shared affine worker
per database and survive original transaction and worker completion.

The implementation preserves the existing native row/index ownership. It adds
no copy of the committed database. The private row ABI advances to version 6;
the row header grows from 96 to 112 bytes before the later mainline HLC merge.
History retention is separate from row/key byte accounting and is not a bounded
history-byte budget.

## Results before mainline integration

Based on `f0d2e5188d133af1115bf607f9ba5d0a69de5483`:

- All 73 component and adapter tests pass in fresh processes, including eight
  registry histories, a controlled concurrent multirow installation, exported
  view lifetime/capacity, range traversal after splits/deletes and stale OCC
  rejection. Four compile-fail doctests pass.
- Strict Clippy, changed-file formatting and the isolated component dependency
  audit pass. The component still excludes RocksDB, SRPC and Raft.
- All 66 native SQL histories and six SQLite differential cases pass with real
  Masstree participants. The adapter run is `20261130T003314-H1PHEq`.
- The same run stops in the linked KV suite at
  `independently_admitted_staged_writers_commit_distinct_keys_on_both_shards`.
  The second writer gets `ReadValidation` after a different key is inserted in
  the leaf containing its absence observation. The oracle is unchanged. The
  preserved directory is `/tmp/mako-kv-history-1630207-1795999231339919645`
  inside the task container. Remaining KV cases and SQL Clippy did not run.
- UBSan passes 492 transaction/datatype cases, 63 tree/row cases and 33 adapter
  cases. The broader runtime build was stopped before qualification to integrate
  mainline. This is not a complete sanitizer-gate pass. ASan and TSan are open.
- The four-CPU upper gate reaches the final negative controls but exhausts its
  300-second wall budget. That run is incomplete, not a proof failure or pass.

The worker-slot refusal test first reported InvalidUse instead of Capacity.
The adapter now returns Capacity, joins the failed startup thread, and keeps the
original participant readable and completable. Earlier negative histories also
caught capture before physical lock release and the absent capture capability.

## Writer cost

A small release-mode diagnostic compares the preceding commit with this source,
using the same native index archive and replacing only its baseline row object.
Each worker repeatedly updates its own preexisting row, checks every prior value
and verifies the final value. Retained-view runs also verify the original zeros.
Three alternating runs use 50,000 operations per worker on CPUs 40 through 47.
Other development work was running; this is not a production performance result.

| Threads | Baseline median operations/s | Current, no retained view | Current, one retained view |
| --- | ---: | ---: | ---: |
| 1 | 1,646,450 | 1,356,236 | 1,201,512 |
| 4 | 6,032,617 | 1,915,771 | 2,848,373 |
| 8 | 7,103,255 | 1,337,079 | 2,174,783 |

The regression is too large to accept. The shared mutex used for row writer
bookkeeping is the first optimization target. Any replacement must preserve
capture exclusion, writer-before-generation observation, retention-floor
publication and fencing. The short diagnostic needs longer isolated follow-up
after that change.

## Next work

Integrate mainline `d056dccf8f5f863959e38521fc27b55c351e068a`, which introduces
full-width HLC metadata and relaxed historical Rocks snapshots. Preserve SQL's
certified fixed views separately from those timestamp-based reads. Then fix
distinct-key absence conflicts and snapshot bookkeeping contention without
weakening the existing histories. Rebuild the private ABI and rerun the complete
native, SQL/KV, Rocks regression, CLI, recovery, protocol and sanitizer gates.

`SQL_STORAGE_ENGINE=masstree bash ci/sql.sh adapter` and the analogous `cli`
command select Masstree and enable the SQL workspace's `masstree-engine` feature.
They require the native link environment. The default remains `rocksdb`.
The [artifact manifest](masstree-read-view-logs.sha256) records successful,
failed and interrupted checks separately through their retained logs.
