# Writing new tree records

A tree insert used to check for a chunk descriptor, look up the old
direct object and look up the descriptor again before deleting it. The
tree has already checked for a comparator-equal key at this point.
A new record receives an ID unique within the database. The Mako
allocator includes the transaction identity and a counter that survives
rollback to a savepoint. That guarantees both representations are absent.

For each direct payload up to 64 KiB, charge the full length and write
the object once. This applies to both external ordering keys and values.
An empty value still needs an object. The existing code handles larger
payloads, replacements, format promotion, chunk validation and deletion.
The tree still uses the operation's undo mark and final page limit check.

## Regression coverage

The new storage test failed on the old path because the trace included
a read of a fresh payload. It now passes for an empty value with an
inline key and a 64 KiB value with an external key. It checks the tree
byte ledger and reachable objects, rolls back the insert, reinserts with
a new identity, grows into chunks and shrinks back to a direct value.
The storage suite passed two unit tests and 95 integration tests. All
156 SQL and C API component tests passed. Storage formatting and the
targeted Clippy checks passed.

## Large matched-row index

The [earlier profile](right-rowids.md) counted reads using the KV model.
Here a separate runner times native session calls and each SQL statement
in `right-and-full-join-with-a-large-matched-rows-index`. Both storage
engines reported the same post-change counts. The baseline full-size
measurement used Masstree.

| Operation | Native reads before | Native reads after |
| --- | ---: | ---: |
| Create both tables | 87 | 81 |
| Insert 10,000 left rows | 52,874 | 22,874 |
| Insert 6,666 right rows | 35,250 | 15,252 |
| Total setup | 88,211 | 38,207 |

The first join still issued 30,017 reads and 63,327 validations on
both engines. The optimization leaves participant checks in place.
The instrumented debug runs on four cores per engine timed out at 90
seconds. Before the change, Masstree also timed out on the full case
with and without selective compiler optimization. The two earlier
RocksDB timing controls used 5,000 IDs and expected results generated
with the pinned SQLite executable. They passed at that smaller size.

All 1,544 right/full join cases passed on the shared KV model. Its
large case took 17.21 seconds. The native runner without instrumentation
gave the following results with the same SQL, expected rows and
90-second deadline. Each entry is one observation on a shared host.

| Runner settings | Masstree | RocksDB |
| --- | ---: | ---: |
| Default debug, one CPU | timeout | timeout |
| Selective optimization, one CPU | 65.39 s | 71.74 s |
| Selective optimization, ordinary scheduling | 74.89 s | 80.05 s |

The optimized builds use Cargo's dev profile with `opt-level=1` for
`sto-core`, `mako-runtime`, `mako-kv`, `mako-sql` and `mako-sql-storage`.
The native runner retains debug assertions. This improves execution
at the expense of compilation time. The data establish the read reduction
independently of scheduling. They do not isolate the effect on wall time
of the storage change alone.

For longer native runs in the build container, use the existing native
link environment and set `SQL_CORPUS_OPTIMIZE=1` for `mako-corpus`.
Only the runner build receives these options. The default is 0. Keep
`bash ci/sql.sh dev` for the mock edit/test loop.

```sh
SQL_STORAGE_ENGINE=masstree SQL_CORPUS_OPTIMIZE=1 \
  bash ci/sql.sh mako-corpus sqlite-sqltests/right-full-join-sqlite.sqltest \
  -f right-and-full-join-with-a-large-matched-rows-index
```

The optimized Masstree CI run passed the original large case in
72.17 seconds. A default debug run passed `two-full-joins`. Both runs
passed all three runner tests, Clippy and the dependency check. An
invalid setting exited with status 2.

The first runner attempt exposed an error in test setup. A pre-existing
empty WAL belonged to the legacy view fixture. The test copied only
the database and then compared the copy against both files. Both the
input to Mako and the separate SQLite inspection now use the existing
snapshot helper. It copies and verifies the database and any WAL,
including a zero-byte WAL. The test still checks both source fingerprints
after import. The [artifact manifest](fresh-payload-logs.sha256) retains
the original failure, source hashes, diagnostic builds and reruns.

## Native recovery checks

Each storage engine passed the 16 distributed and 10 replication test
entries in fresh processes. Those counts include one child entry point
per suite. The histories include prepared writes, lost replies, index
migration, leader replacement and restart. This is the existing recovery
selection. Further failure combinations in the SQL plan remain open.
