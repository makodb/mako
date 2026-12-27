# SQLite read-view requirements

The pinned SQLite 3.50.4 oracle confirms a stronger requirement than avoiding
mixed read prefixes. A transaction fixes its read snapshot on its first read,
including tables it has not yet visited. `BEGIN DEFERRED` alone does not fix
that snapshot. Commit releases it. A stale read transaction that attempts a
write returns `SQLITE_BUSY_SNAPSHOT` and retains the read transaction until
rollback.

The new `legacy_late_participant_can_advance_the_view_and_commit` history shows
why incremental read-set validation alone is insufficient:

1. Seed `a = 0` and `b = 0` on separate Mako participants.
2. The reader obtains `a = 0`.
3. A writer changes only `b` to 1 and commits.
4. The reader first contacts the second participant and obtains `b = 1`.
5. Reader commit succeeds because every retained dependency is still current.

That history has a serial order placing the reader after the writer, and no
mixed committed state. It still differs from SQLite, where step 4 returns
`b = 0`. Revalidating `a` before returning `b` would not detect the difference.

## Evidence

The concrete KV suite now passes five histories plus its child-process entry
point. The pinned SQLite C oracle passes four assertions covering unread-table
visibility, a writer changing both tables, deferred snapshot establishment and
a failed snapshot upgrade. Its existing RETURNING-finalization assertion also
passes. The oracle uses two connections to one WAL-mode database and orders
operations by completion, without timed races.

Run `SQL_BUILD_DIR=/build bash ci/sql.sh oracle` in the build container. It
builds `scripts/sql/oracles/read_view.c` against the pinned amalgamation and
retains the fixture directory on failure. The successful run is
`/var/tmp/mako-turso-sql-build/runs/20261129T061933-CJgvvI`.
The KV run is `/var/tmp/mako-turso-sql-build/logs/mako-kv-read-histories-03.log`.
Source, log and oracle-pin checksums are in
[read-view-logs.sha256](read-view-logs.sha256).

## Next implementation

Do not select incremental validation alone as the SQL read contract. SQL needs
a retained distributed read view established on its first storage access. Rows,
indexes, schema cookies, absence and scan predicates must all use that view.
Staged writes remain private and visible to their own transaction. Write commit
continues through Mako's existing OCC and durable distributed commit path.

The next model will evaluate eager capture of participant views followed by a
common consistency check before any SQL result is delivered. Rocks already
retains an immutable engine snapshot for each participant. A whole-engine
change generation and outstanding write reservations can potentially certify
that all captured views coincide at a common point. This would acquire no
read-side writer lock, but would contact every relevant participant at view
creation. Its topology, admission, failure and scalability costs must be explicit.
This is a candidate to prove and test, not an implemented guarantee.

The check must reject partially installed distributed writes, including writers
whose decision is durable but whose participants have not all completed. It must
also cover routing changes and read-only completion. A read-only transaction
using a certified retained view should not fail simply because later writers
changed its dependencies. Permitting such completion needs a proof that the
attempt staged no writes; the current commit protocol must not be bypassed for
writing transactions.

Masstree exposes historical visibility controls, but the shared storage API does
not yet provide a certified retained-view operation. Audit history retention,
absence and range semantics before relying on those controls. A later lazy
capture design would need equivalent history and ordering guarantees. Neither
SQL nor its tests should assume those guarantees before qualification.
