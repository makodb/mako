# V1 sessions, transactions and recovery

The [register](recovery.json) binds each `recovery.*` obligation to
[clauses and source spans](../rules.json) and complete histories. A C
operation can dispatch several commands. Its required command events,
application result and subsequent reads are separate observations. A
successful return alone cannot establish the stored effect.

Use a standalone for ordinary concerns and storage recovery. Use a
single writable replica member for sessions, transactions and retries.
The `session-store` variant shortens synchronization to one second.
The `test-replica` variant enables controlled server faults. Session
listings, counters, setup, flushes and fault controls are fixture
observations. They confer no general administration capability.

## Session lifetime and ownership

| Operation | Required observation |
|---|---|
| `startSession: 1` on admin | Return a fresh BSON UUID in `id.id` and `timeoutMinutes` of 30. Ordinary session operations send `lsid: {id: UUID}`. |
| `refreshSessions` | Accept an array of identifiers. Refresh two live sessions and continue a cursor. Also check the empty, previously unknown, repeated and mixed cases below. |
| `endSessions` | Accept active or unknown identifiers. End active sessions after draining cursors. There is no synchronous reclamation guarantee. |
| `killSessions` | Close the selected session's cursor. Its `getMore` fails with code 43. A second session can drain its own cursor. A new operation may reuse the killed UUID. Killing a missing session leaves it absent. |

For all three array commands, [typed selector cases](../mongo80/declared_sessions.py)
pair valid parent IDs and binary owner digests with a binary scalar
instead of the array, a malformed UUID or a string owner. Reject each
bad request. The original cursor remains usable and the C command helper
reports the failure. An absent, added or different session on `getMore`
is a separate error. Attempt cleanup with the original owner, permitting
prior disposal.

[Explicit C sessions](../mongo80/session_client.py) have driver-generated
subtype 4 UUIDs. Creating the handle needs no server `startSession`
command. With ordinary retries disabled, acknowledged explicit and
implicit operations carry a session ID without `txnNumber`. Keep the
original ID across all batches. For `find_with_opts` and `insert_one`,
reject local session handles from another client or already destroyed.
Check the two distinct explicit and implicit IDs on the final
`endSessions` command start. The destructor does not expose a reply.
Reject both `snapshot` and `causalConsistency` true together, and reject
an explicit session on an unacknowledged insert, before dispatch.

## Concerns and repeatable reads

- On a quiescent standalone, `local` and `available` have the same result
  and batching for the selected find, aggregate, count and distinct
  operations. On C find and aggregate, operation settings override
  collection settings. Omit an unset level and omit read concern on
  `getMore`. Scalar read concern or a non-string level on find is a local
  argument error.
- [Standalone writes](../mongo80/concerns.py) use `w: 1` for acknowledgment
  or `w: 0` with OP_MSG `moreToCome` for silence. Test both with journal
  options omitted and with `j: false, wtimeout: 2000`. Read back the
  prefix retained before a duplicate in an ordered batch. At zero, the
  C result omits counts, inserted IDs and remote errors. Negative `w`
  or `wtimeout`, nonboolean `j`, and `j: true` with zero cause a local
  insert error and no write.
- [Explicit causal sessions](../interface.md#causal-consistency) default
  to enabled. Track `operationTime` and `$clusterTime` through majority
  operations and a write error. Use the established operation time as
  `afterClusterTime` on applicable initial commands, preserving a selected
  read level. Include a two-namespace majority bulk. Opting out retains
  clock tracking and removes this bound.
- [Snapshot reads](../mongo80/snapshot.py) bind the first majority-committed
  `atClusterTime` in the cursor, or at top level for distinct. Reuse
  this instant after intervening writes. The C snapshot getter starts
  unset and then retains the selected time. Reject starting a transaction
  in that session locally. Outside transactions, snapshot count and
  simultaneous `atClusterTime` and `afterClusterTime` fail with code 72.

## Transaction transitions

[Standalone controls](../mongo80/standalone_transactions.py) use a valid
session UUID. A numbered retryable insert and the first insert of a
transaction each fail with IllegalOperation (20). An independent find
checks the unchanged seed after each failure. An ordinary insert still
succeeds.

On the member, use the following [state transitions](../mongo80/transaction_client.py).

| Transition | Required fields, result and state |
|---|---|
| Begin | Increment the session's int64 number. C enters starting locally. Reject a second start and unacknowledged transaction writes. A malformed first update leaves the starting state intact. |
| First statement | Send `lsid`, `txnNumber`, `startTransaction: true`, `autocommit: false` and any selected read concern. Omit statement write concern. A successful statement enters in progress. |
| Continue | Keep the identity and `autocommit: false` on further operations including `getMore`. Omit start and statement concerns. A first client bulk goes to admin. An explicit bulk statement write concern fails locally and leaves an empty transaction. |
| Commit or abort | Use admin, the same identity, `autocommit: false` and terminal write concern. Allow a structured comment. Commit publishes all staged changes. Abort discards them. Only commit takes the configured `maxCommitTimeMS` as int64 `maxTimeMS`. |
| Empty and repeated calls | Empty completion and repeated empty commit are local. Reject completion before start, repeated abort, abort after commit and commit after abort. Reissue a nonempty commit with the same identity, majority and the original timeout or 10000 ms if absent. |

Use omitted, empty, local, majority or snapshot read concern in the
[isolation cases](../mongo80/read_admission.py). Initial available and
linearizable fail with 72, an unknown level with 9 or 2. A following read
and abort receive 251. Repeating majority or snapshot on a second find
fails with 72 and still allows commit. For C options, use explicit
transaction values, then session defaults, then client settings by field.
Exercise majority reads, primary preference, `w: 1` and a 30000 ms commit
limit with local and 45000 ms overrides. A collection default of `w: 0`
does not suppress acknowledgment inside the transaction.

[Visibility histories](../mongo80/transactions.py) compare private,
outside and second-session reads. Stage changes across two collections.
An open reader retains its original view across another commit. Equal
keys in separate collections survive either commit order. A competing
insert or a stale snapshot update fails with WriteConflict (112). A later
commit fails with NoSuchTransaction (251). Require
`TransientTransactionError` and exclude `UnknownTransactionCommitResult`.
Read back the winner only. A commit with `w: 10` on one
voter publishes the insert and returns `ok: 1` with write concern error
100. The C call fails in committed state with neither label.

At local concern, create a collection or build an ascending index in a
missing or newly created empty namespace. A second C client checks the
catalog before and after both commit and abort. Reject explicit creation
at majority or snapshot, a new index on a preexisting or populated
collection, and in-transaction catalog listing. Abort cleanup may return
251 if the server already aborted. Verify catalog and document rollback.

## Interruption and recovery

1. [Retryable writes](../mongo80/retry.py) use increasing session numbers
   shared with transaction starts. Omit transaction-only flags. Replay
   an insert, ordered or unordered insert batch, single-row update,
   delete or image-returning modification with the same identity.
   Require the original counts or image and just one data effect.
   Multi-update, multi-delete and ordinary reads carry no retry number.
2. With `retryReads` enabled, a lost initial find or read-only aggregate
   reply permits one retry and one delivery. With retries off, return a
   socket error and no rows. A lost ordinary continuation returns only
   the delivered prefix and an error. Never replay that continuation.
3. [Server fault cases](../mongo80/server_commit.py) interrupt insert,
   update and find-and-modify before or after a retryable write commits.
   Verify the retry and final collection. Two pre-commit losses exhaust
   the retry and return a socket error labeled `RetryableWriteError`.
   A separate relay records and withholds successful write replies.
4. During a transaction, a first insert or find interrupted before
   execution gets one attempt and a transient transaction error.
   Abort with the original identity and retire the dirty session. The
   next implicit read must use another UUID and see no write.
5. [Lost commit acknowledgment](../mongo80/transaction_commit_loss.py)
   uses two C clients. The writer sees its increment and insert while the
   reader sees only the original row. With ordinary retries disabled,
   record the first successful commit response and close the connection
   before delivering it. One C call issues exactly two commit commands.
   The second retains the transaction and 20000 ms commit limit, upgrades
   `w: 1` to majority with a 10000 ms write timeout, and succeeds. The
   reader sees the insert and exactly one increment.
6. [Callback deadlines](../mongo80/transaction_timeout.py) use a 10 ms
   test limit and a 100 ms delay. A transient callback rejection aborts.
   A commit failure with code 251 carries either the transient or the
   unknown-result label. Preserve the error without another attempt.
   Verify no visible insert at readback. This read alone cannot establish
   the final disposition of an unresolved transaction.
7. Interrupt and restart a standalone on the same store after journaled
   `w: 1, j: true` writes or an explicit flush. Require exact rows on
   fresh reads. Separately, after session synchronization and flush,
   restart the single voter, await primary status and check the unexpired
   session UUID and owner.

## M5 source decisions and limits

- **Unknown refresh.** Apply `session.refresh_visible` to the fresh,
  unauthenticated member. The [8.0.38 workload](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/refresh_sessions_command.js#L54-L87)
  counts novel refreshed UUIDs. Require one record after a single,
  fourfold or mixed refresh. Check the local cache and the store after
  a newer marker synchronizes. An empty refresh and ending or killing a
  missing UUID create no record. Retain the manual's no-match prediction
  `session.refresh_missing` for separate scoring of the all-unknown cases.
- **Creation attribution.** For a namespace created by an earlier
  statement in the same transaction, V1 requires a Boolean if
  `createdCollectionAutomatically` appears, the specified index counts
  when returned, and the observable catalog and documents after completion.
  This is the scope of `txn.catalog_attribution`. The field description
  for `createIndexes` concerns the individual statement. The broader
  [decision ledger](../reviews.json) requires false when present under
  `txn.catalog_automatic`. Retain that separate assertion and any failure.
  The V1 checks establish visibility and type only for this field.

The selected histories do not cover expiry by passage of time, child
sessions, cluster-wide session administration, prepared transactions,
arbitrary concurrent schedules, elections between multiple members,
sharded recovery, or process failure during a multi-document commit.
The lost commit reply and process restart cases exercise separate
failure boundaries.
