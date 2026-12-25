# Executable interface semantics

Version 8.0, private standalone, one-member and three-member replicas and a router.
Writers follow explicit schedules. This is a **partial specification**.
[Rules](rules.json) identify the approved obligations and evidence.
[The transition system](mongo80/model.py) and its pure subroutines define
the executable part. Each [history](mongo80/histories.py) is a witness.
No implementation is an input to these definitions.

## Judgment

Let `C` be a namespace, `D` a finite partial map from int32 identifiers to
BSON documents, `L` a finite map from symbolic cursor names to remaining
ordered rows, and `X` a set of closed handles. Start at
`Σ₀ = (C, ∅, ∅, ∅)`. The compilation judgment is

```text
     command q is within the domain of clauses R
     transition(q, Σ) = (Σ′, P)
     ────────────────────────────────────────────
     Σ ⊢ q ⇝ Σ′, P, R
```

Here `P` is a predicate on a reply. A history is
compiled by folding this judgment over all its inputs before connecting.
If a premise fails the result is **unmodeled**, no expectation is emitted
and `Σ` remains unchanged. Domain rejection cannot be translated into a
predicted server error. A specified server failure is itself a transition
with an explicit error predicate and effect.

Execution has a separate environment `ρ`, initially empty apart from
the deployment's own member address and, for a router, its config
connection string derived from that address and the set name. It substitutes
bound handles into the next request. The adapter transmits that request to
a single endpoint, inspects the envelope and checks `P(reply, ρ)`.
A successful check can bind a new opaque value. A failed check publishes
no bindings. Subsequent requests cannot change expected rows, counts,
errors or rule selection based on a reply. Stop the failing history and
report the first failing step with the clause IDs. No observation crosses
a history or a target boundary.

## Single config shard

The [router profile](mongo80/routing.py) uses a single voting config
server member and a router. Setup is a state transition from an empty
cluster to a cluster whose only shard is the config server. On the
member, initiate a replica set with `configsvr: true`, wait for its
primary and verify the member configuration and feature version 8.0.
On the router, require writable discovery with `msg: "isdbgrid"`, an
empty shard list, successful [conversion to a config shard](https://www.mongodb.com/docs/v8.0/reference/command/transitionFromDedicatedConfigServer/)
and a singleton shard list naming `config`. A failed setup blocks
subsequent operations. The address comes from the owned deployment.
Require the advertised host and both inverse mappings returned by
[getShardMap](https://www.mongodb.com/docs/v8.0/reference/command/getShardMap/)
to identify this same member. Preserve all BSON pairs in the three
mapping documents, including the reply of the C driver. Validate every
pair against the deployment. Independently fail the documented uniqueness
check on any repeated field name. At all other paths the decoder still
rejects duplicates before matching. The steps identify the intended listener
before connecting. Only the member can report `shardingState`.

Use separate database names for automatic placement and explicit
assignment. The only primary shard in this profile is `config`. Apply
the ordinary document and cursor rules through the router, including
the data after a failed change to the primary shard. Inspect public
commands and application data. The [internal catalog schema](https://www.mongodb.com/docs/v8.0/reference/config-database/#restrictions)
is not a release obligation. Use the C driver's discovered topology
with a single router seed. Check its admin command events, replies and
CRUD results. The separate profiles below extend this initial model.

### Second shard membership

The [two-shard model](mongo80/owners.py) uses one private config shard
and one independent single-member data replica set. Both have dedicated
listeners and stores. Instantiate the two connection strings from the
runner's own ports before the first request. Only the router, config
member and data member may receive requests. A failed setup blocks all
dependent histories.

Let C and D denote the two sets' connection strings. Initially require
the singleton membership {config ↦ C}. Start a writable primary for D
with a distinct set name and no user data. Verify its member list.
[shardingState](https://www.mongodb.com/docs/v8.0/reference/command/shardingState/)
on that member must report disabled. On the router send
[addShard](https://www.mongodb.com/docs/v8.0/reference/command/addShard/)
with the explicit name east and obsolete option maxSize. Require code
72, unchanged membership and disabled status on D. Remove that option
and require success. Membership becomes {config ↦ C, east ↦ D}.

Check the [listShards](https://www.mongodb.com/docs/v8.0/reference/command/listShards/)
array as an unordered multiset of exactly two records. Require each
name, host and state 1, and forbid maxSize. The new member must report
enabled, the assigned name and config server C. Repeat the list command
through a separately discovered C client. Require the command event
and its application result. A read-only projection on the documented
[config.shards records](https://www.mongodb.com/docs/v8.0/reference/config-database/#mongodb-data-config.shards)
also checks that transition in this specific version. This diagnostic
does not define a public catalog format. The membership checks alone
give no credit for data placement, migration or fault tolerance.

### Default write concern at shard admission

The [admission cases](mongo80/shard_admission.py) use a fresh cluster
and an independent, empty replica set for each attempt. Both sets have
one voter. Configure the candidate in ordinary replica mode, then
restart the same member with `--shardsvr` using its original directory
and address. Wait for its primary. On each side read the default
write concern and distinguish a global setting from the implicit
majority default.

The [release schedule](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/cwwc_conflict_add_shard.js)
distinguishes these initial conditions.

| Candidate | Cluster | First add | Change before retry |
|---|---|---|---|
| Implicit | Implicit | Pass | None |
| Implicit | Explicit 1 | Pass | None |
| Explicit 1 | Explicit 1 | Pass | None |
| Explicit majority | Explicit majority | Pass | None |
| Explicit 1 | Implicit | Error | Set cluster to 1 |
| Explicit 1 | Explicit majority | Error | Make either side agree |
| Majority without journaling | Majority with journaling | Error | Make either side agree |

Run the last two rows twice. After a rejection verify that the
cluster still lists only the config shard and that the candidate
has no shard identity. Preserve both defaults. For a correction
on the candidate, reopen it as an ordinary replica, set the
matching concern and restart again in shard mode. Retry the same
address and name. After success verify both entries, the candidate
identity and the cluster default.

The release declares two optional shard-only fields. The admission
profile makes a narrower prediction on a primary before registration.
An ordinary replica must omit both fields. After conversion require
`isImplicitDefaultMajorityWC: true`. Require `cwwc` with the persisted
explicit concern if one was set and omit it otherwise. Keep the
other internal shard greetings conditional and ordinary member
omissions mandatory.

### Database placement on two shards

The [shard id examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/shard_id_test.cpp#L45-L59)
distinguish an empty id from a nonempty identifier. Require a
command error for an empty id on movePrimary, moveRange,
mergeAllChunksOnShard and the optional destination of removeShard.
Check primary assignment, range boundaries, residence or membership
as appropriate. On moveRange, make a separate request naming a
nonmember. The name passes the input shape check. The recipient
must still belong to the cluster. Verify the existing layout and
data after each error and the changed layout after a valid move.

Let P be a partial function from application database names to
registered shard names. A successful explicit
[enableSharding](https://www.mongodb.com/docs/v8.0/reference/command/enableSharding/#primary-shard)
for (d, s) sets P(d) = s if undefined and succeeds unchanged if
already equal. A different existing value requires a command failure
and preserves all state. Check the published primary field in
`config.databases` for each selection and conflict.

In the absence of migrations, an unsharded collection in d is created
on [its primary shard](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-shards/#primary-shard).
Use two fresh databases with the same collection name and overlapping
identifiers, assigned to different primaries. Route all application
operations through the [query router](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-query-router/).
Apply the ordinary document model separately to each namespace.
An ordered duplicate at position zero preserves all rows. Apply one
increment and one deletion, then check the filtered count, two sorted
batches, the closed handle and descending aggregation. In this
quiescent profile issue read-only diagnostic finds directly on both
members after insertion, rejected reassignment and final mutation.
Require exactly the selected rows on P(d) and no rows on the other
member. The checks exclude stale copies during migration.

For a third database require the C client's admin event before
collection access. Check every operation and refresh against that
handle's database, including the aggregate generated by counting.
This client schedule excludes retries and distributed transactions.

### Two-shard recovery

Use a separate deployment for the [recovery history](mongo80/owners.py).
Insert, update and delete through the router in one database per
primary. Check placement and flush the data member, then the config
member with [fsync](https://www.mongodb.com/docs/v8.0/reference/command/fsync/).
Allow no intervening application mutation. Terminate both owned members
without a clean shutdown. A separate router, if present, is stopped
before the interruption.

Reopen each member at its original port with its own persistent directory.
Wait for both writable primaries, then establish a fresh router connection.
Reconstruct only deployment addresses. No cursor or session binding
survives. Do not reinitiate, readmit or reassign either primary.
Require both named members, the remote identity, both database
assignments, the exact sorted rows through the router and the original
residency on each member. After all these checks insert a new remote
row. Check its routing and the absence of a second copy. This is a
[replica recovery](https://www.mongodb.com/docs/v8.0/core/journaling/)
case with two independent flushes. It excludes unacknowledged
mutations, host power failure and multi-member rollback.

### Empty database moves and draining

The [ownership changes](mongo80/owners.py) use one independent
deployment per history. On an empty database issue
[movePrimary](https://www.mongodb.com/docs/v8.0/reference/command/movePrimary/)
through the router. No read, write or DDL can overlap the command.
Require the new primary before the first collection is created.
Check subsequent writes and reads in both directions with a raw
client, plus a separate C call sequence from config to east. This
profile moves no live collections and requires no migration time.

For [removeShard](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/)
on east let B be the set of databases still assigned to it. There
are no collections or chunks to move. The first valid call starts draining.
Both shards remain listed and only east reports draining. Check two
distinct barriers to completion.

* With one database assigned to east, require that name in dbsToMove
  and an ongoing response with one database remaining. Move the
  primary to config and verify the new assignment.
* With no assigned database, stop the balancer before the first
  removal call. Verify the off state before both removal calls.
  Require an ongoing response and continued membership before
  restarting the balancer. The explicit disabled-balancer condition
  includes empty shards. Check it separately with an outstanding
  database and keep a premature completion as a failure.

The [destination controls](mongo80/migration_fields.py) use an
additional deployment. Reject binary `destinationShard` before
removal. Check the primary and require both shards still registered
with neither draining. Supply a registered destination as a string
and check that the database still needs a move. Reject a binary
`to` in that move, verify the old owner again, then require a
completed move with the typed destination.

In both cases require the ongoing remaining counts to be integral,
with dbs = |B| and zero chunks, jumboChunks and collectionsToMove.
If B is empty allow an omitted or empty work list. With balancing
enabled and no remaining obligations, require completion for east
and exactly the config shard still listed. Only an ongoing response
with zero counts permits another poll within the 30 second test
window. Do not reuse the removed data directory for readmission.

#### Evacuating the final interval

The [two populated donors](mongo80/drain_last.py) start with three
intervals. Move the empty middle interval to east and populate only
that interval. Before draining, check its UUID, owner and boundaries.
The database primary remains on config. Check every row through the
router and on each physical member before and after manual migration.
Use synchronous deletion and require an empty donor after the move.

* For a single small record, start draining with the balancer already
  stopped. Require exactly one remaining chunk with no jumbo flag and
  no database or unsharded collection on east. Move it back to config.
  Apply the same disabled-balancer rule as for an initially empty donor.
  A premature removal still fails the check. Only the exact completed
  reply for east permits checking the resulting one-shard membership
  and the subsequent ShardNotFound error after balancing restarts.
* For the [8.0.38 jumbo case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/shard_drain_chunk_size_behavior.js#L59-L121),
  place sixteen 256 KiB payloads under one key with a 1 MiB range
  setting. Enable balancing, start draining and wait for the donor's
  jumbo marker. Stop balancing and check both mode and round status.
  Require one remaining chunk and one jumbo chunk. Use
  `forceJumbo: true` to move the interval without an intervening
  flag-clear command. The release test waits for [completed removal](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/libs/remove_shard_util.js#L17-L46)
  while balancing remains off. Allow only zero remaining work while
  polling. Check the balancer again, then require just the config
  shard in the listing. Independently score the [manual's rule](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/)
  that east remains registered and draining until balancing resumes.
  No host bindings from the primary predicate enter that comparison.

After either sequence, verify the primary assignment, all three
intervals and the full routed result. Neither case relies on an
in-progress balancing round completing after `balancerStop`.

### Conversion to a dedicated config server

The [conversion schedules](mongo80/dedicated.py) start with both
replica sets admitted at FCV 8.0. Only east holds user data. Use a
fresh cluster for each schedule. Issue all membership changes through
the admin database on the private router.

1. Start [conversion](https://www.mongodb.com/docs/v8.0/reference/command/transitionToDedicatedConfigServer/)
   and require `started` for config. In three schedules, config still
   owns the primary of one empty database. Require both memberships,
   only config marked draining, and an `ongoing` status naming the
   outstanding primary. Move that primary to east. The fourth schedule
   has no assignment to move.
2. Poll for `completed` for config. Follow the [removeShard status rules](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/).
   An ongoing reply must report no database, collection or jumbo chunk
   remaining. The count of chunks must be a nonnegative integer.
   These schedules select no particular number of internal chunks.
   The [config shard procedure](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-config-servers/#downgrade-feature-compatibility-version)
   also permits `pendingDataCleanup` after data and primaries have left.
   Wait and poll again. If present, check the nonnegative range deletion
   count and do not allow a pending database or collection to reappear.
   Neither intermediate state satisfies the completion check. The
   procedure's later downgrade step is outside these 8.0 schedules.
   Require both [listShards](https://www.mongodb.com/docs/v8.0/reference/command/listShards/)
   and the projected config catalog to contain exactly east.
3. Check the existing database and its sorted rows, then update a row.
   Require the update through the router and directly on east. Reject
   assignment to the dedicated server. An explicit assignment to east
   and an automatic assignment must both place new writes there.
4. [Restore the config shard](https://www.mongodb.com/docs/v8.0/reference/command/transitionFromDedicatedConfigServer/).
   Require both original addresses without a draining flag set, verify
   the existing data on east, then assign a fresh database to config
   and check physical placement on both members.

The durable schedules interrupt both members after independent flushes
either while the empty primary still blocks completion or after east
becomes the sole shard. Reopen both sets at the original addresses.
Check the phase, peer identity and application rows before another
membership change. Migration of populated ranges during conversion,
failover and concurrent admission remain outside these four schedules.

### Draining unsharded collections from config

The [populated schedules](mongo80/dedicated_load.py) assign one database
to config and leave east available. Create two ordinary unsharded
collections and confirm both physical placements on config.
The [conversion command](https://www.mongodb.com/docs/v8.0/reference/command/transitionToDedicatedConfigServer/)
uses the [removal status and work lists](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/).
Require `started` and then `ongoing` with one database and the two
distinct collection namespaces in either order. The ongoing count
must agree with the list. Drop only the disposable scratch collection
and query status again. Require exactly one remaining namespace.

* In a disposable database, drop the second collection too. After
  conversion, write a fresh collection at the new primary.
* On the preservation path, use [moveCollection](https://www.mongodb.com/docs/v8.0/reference/command/moveCollection/)
  to move the remaining collection to east. Bracket it with the same
  router clock and enforce the five-minute minimum. Issue no other
  command during the move. Require catalog membership, east as the
  owner and all original rows on east and through the router.

Now require `ongoing` with no remaining collection and the original
database primary outstanding. Move that primary to east while the
cluster is quiet. Require the new primary, completion and exactly one
application shard. On the preservation path check a routed update on
east, restore config as a shard and verify the same updated rows and
database assignment. Persistent variants restart both members with the
draining flag set, after the scratch drop or after the collection move.
Recheck the outstanding work before continuing. These checks do not
cover migrating sharded chunks or moving multiple collections at once.

### Sharded ranges during config conversion

The [range schedules](mongo80/dedicated_ranges.py) stop the balancer
before starting a config drain. Keep one database assigned to config.
The database holds a single sharded user collection with no zones,
jumbo labels or active defragmentation. The application owns either
one chunk on config or three chunks with the interior one on east.

1. Require `started`, the outstanding primary and no manual collection
   move. A sharded collection is drained by chunks. Check the
   membership flag and stopped balancer. On restart keep the original
   collection UUID, flush both members and verify the same conditions.
2. With no concurrent migration, bind the positive result of a filtered
   [count](https://www.mongodb.com/docs/v8.0/reference/command/count/)
   of [chunk rows](https://www.mongodb.com/docs/v8.0/reference/config-database/#mongodb-data-config.chunks)
   for the donor. This includes internal chunks. Require the next
   [status](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/)
   to be ongoing with that total, one primary, no jumbo chunks and
   no unsharded collections to move. Verify the application interval
   map by UUID and all private reads.
3. For one chunk, drop the disposable collection and confirm the
   primary still blocks completion. Move the primary, start the
   balancer and check completion and the surviving membership.
   For three chunks, update one row on each owner. Verify targeted
   and merged reads, member data and unchanged boundaries. Require
   [noncompliance](https://www.mongodb.com/docs/v8.0/reference/command/balancerCollectionStatus/)
   with reason `draining` and the integer default size. End this
   schedule while the balancer is still stopped.

### Automatic evacuation of one range

The [automatic migration programs](mongo80/dedicated_auto.py) use the
same one-chunk setup. The balancer is initially stopped. One config
shard owns an ordinary, populated collection sharded by ascending
`_id`. Only one data shard can receive it. Start conversion and
check the remaining work. Start the balancer without issuing a
collection move, a range move or a drop.

* Capture the collection UUID before the drain. Use this value to
  query chunk ownership. The only pending result is one chunk on
  config. Require one chunk on east. Bound the test at 120 seconds.
  The [migration procedure](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#range-migration-procedure)
  places the change of ownership after copying and synchronization.
  Old physical bytes can await deletion after publication.
* Require the original UUID in the [physical catalog](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/)
  of the receiving shard. Require identical ordered payloads from the
  router and directly from the new owner. Update a row by its key.
  Restart schedules reopen both members here and check the row and
  UUID again while the database primary still belongs to config.
* Move the primary to east on a quiet database, verify the assignment,
  insert a new row and recheck identity, placement and every row.
  A longer schedule waits through conversion and any pending cleanup
  and repeats the checks with only east available for application data.

The indexed schedules create a regular ascending index on `rank` and
a [TTL index](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#std-label-cmd-createIndexes-expireAfterSeconds)
on `reviewed` with a 600-second interval. No row has that expiry field.
The migration procedure requires the recipient to build missing indexes
before receiving the documents. Check the observable result with the
empty cursor options used in [libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L1101-L1122).
Require the identifier index and both ready secondary definitions
in any order in each [owner catalog](https://www.mongodb.com/docs/v8.0/reference/command/listIndexes/).
A [hinted query](https://www.mongodb.com/docs/v8.0/reference/command/find/)
selects ranks of at least five. The matching identifiers in order are
`[4]` before and after the move, `[0, 4]` after the update and
`[0, 4, 11]` after the insert.

The domain excludes concurrent builds, overlapping writes, zones
and a recipient already holding a range of this namespace.

### Waiting for an evacuated range

Keep the default conversion separate from the
[short deletion schedule](mongo80/dedicated_auto.py). On the disposable
config shard primary read the [default delay](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.orphanCleanupDelaySecs)
of 900 seconds. Set it to 15 seconds and read it back before starting
the balancer. Read the donor's `hello.localTime` just before enabling
balancing. No application cursor is open on the range.

Once the sole chunk belongs to east, raise the delay to 240 seconds
on the donor. Without a stepdown a change affects new deletion tasks
only. Issue [cleanupOrphaned](https://www.mongodb.com/docs/v8.0/reference/command/cleanupOrphaned/)
on that primary for the whole namespace. This command waits for cleanup.
Require success and at least 15 seconds between the first clock sample
and a new one after the reply. The interval includes migration and
therefore gives only a lower bound on the entire operation.
Allow 120 seconds for the wait command as a test budget.

Restore 15 seconds on the private donor, then run all payload, primary
move and final conversion checks. The command must reach `completed`.
An intermediate `pendingDataCleanup` is never a substitute. The default
and configured schedules share the same completion predicate.

For the populated default-delay case the harness allows 1,920 seconds
after the first poll if the donor reports valid pending cleanup.
This covers two 900-second waits plus two minutes of scheduling time.
The balancer may [queue deletions](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#asynchronous-range-migration-cleanup)
for application and internal ranges. No new response resets the timer.
The manual specifies a minimum delay and gives no completion deadline.

#### Observing the deletion task

The `dedicated_auto_watched` history uses the same single-range input
and a second observation on the donor. Keep the immediate schedule as
its own history. Publication of the new owner alone does not establish
when the donor made its deletion task ready.

1. Read `config.rangeDeletions` on the donor by the bound collection
   UUID. Require an empty cursor before enabling balancing. After the
   ownership change, look for a [task](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/s/range_deletion_task.idl#L42-L88)
   without the [pending flag](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/updates_to_rangedeletions_collection_trigger_range_deletions.js#L121-L144).
   Only an empty closed cursor permits another poll. Require one delayed
   task for this namespace on the config shard, the full MinKey to MaxKey
   range and [four orphan documents](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/range_deletion_updates_orphan_count.js#L29-L43).
   Bind its migration UUID independently of the collection UUID.
2. Use the [release timeout example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/cleanup_orphaned_with_resumable_range_deleter.js#L51-L69)
   with a one-second command deadline during the 15-second delay. Require
   code 50 and a message. The absence of a reply cannot satisfy this case.
   Read again by collection UUID alone and require the same task. Sample
   the donor clock before the short delay can expire.
3. Raise the delay to 240 seconds and wait for unrestricted cleanup of
   the namespace. Require the original 15-second lower bound, an empty
   task cursor and a donor clock still inside the longer interval. These
   bounds describe this single-range witness. The manual promises no
   upper bound on other migrations. Check recipient data and complete
   the conversion as in the immediate history.

### Evacuating a split collection

The [three-range programs](mongo80/partition_drain.py) split at 0 and 20
and [disable automatic merging](https://www.mongodb.com/docs/v8.0/reference/command/configureCollectionBalancing/).
With balancing off, leave the donor with its left interval, its right
interval, both outer intervals or the entire collection. The recipient
owns all other intervals. Each record has the same BSON width. A manual
move waits for physical deletion before the automatic phase begins.

Start the conversion, check the outstanding primary and enable balancing.
At every poll require three ordered placements with the original UUID.
Each initial recipient interval must stay on the recipient. Either
outer interval can move first. Require all three intervals on the
recipient within a single 120-second observation window.

Count only the original donor records as orphans during the delay.
After an explicit cleanup wait, require none. Check that routed reads
and direct recipient reads contain all eleven records once. Update a rank
in each interval and insert one record. Require all twelve and preserve
the original UUID and ready rank index through a database primary move.
The restart schedule interrupts the cluster between the writes and
the primary move. Recheck the payload and hinted reads on reopening.
The schedules exclude overlapping writes and index builds.

### Pausing automatic range migration

The [pause schedules](mongo80/partition_pause.py) use a collection with
both outer ranges on the config shard and the middle range on the other
member. Start a drain while the cluster balancer is stopped. Test
[migration permission](https://www.mongodb.com/docs/v8.0/reference/command/setAllowMigrations/)
and [collection balancing](https://www.mongodb.com/docs/v8.0/reference/command/configureCollectionBalancing/)
separately and together. The latter option requires 8.0.10 or later.

For each outstanding exclusion, update a row on each owner. Start
balancing, read the [round count](https://www.mongodb.com/docs/v8.0/reference/command/balancerStatus/),
then require a strictly larger count in running mode. Equal counts can
be retried within one 120-second window. A decrease or a stopped mode
fails immediately. Stop the balancer and check all three intervals,
UUIDs, indexes, resident rows and routed results before releasing one
exclusion. In the restart case, reopen both members before observing
the first round. No count crosses that boundary.

Once both controls permit movement, require evacuation of the two
outer ranges, all eleven records on the recipient, the updated ranks
and the five retained records on the donor within its cleanup delay.
Turning off migrations during an in-flight copy remains separate.

### First writes with a dedicated config server

The [first-write schedules](mongo80/dedicated_writes.py) distinguish
two catalogs. After conversion the only application shard is east.
[getShardMap](https://www.mongodb.com/docs/v8.0/reference/command/getShardMap/)
still includes the config server. Require a reversible mapping between
each name, its one-member connection string and its host. All addresses
come from the private deployment. Reject duplicate or unrecognized keys.

Use a fresh database with no explicit primary selection. Check its
absence in `config.databases` before and after a read. Then exercise
one of five [creation paths](https://www.mongodb.com/docs/v8.0/core/databases-and-collections/).
The first three store the same document by insert, update with upsert
or findAndModify with upsert. The other two begin with collection
creation or an [index build](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/).
Require the correct indexes before inserting data. A control creates
the collection explicitly before the build. In both index schedules,
check the [raw shard result](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#output-example)
for the data member and check the index count when reported.
The [FCV 8.0 creation path](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/sharding_feature_flags.idl#L182-L189)
excludes implicit shard creation. Check false if the build reports an
automatic-creation flag, even when this is the first routed mutation.
The [release fixture](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/create_indexes.js#L46-L60)
conditions its positive flag assertion on the earlier path. Retain the
original positive interpretation on the outer and raw replies as a
separate comparison. Check every address pair and require unique
names independently on all three maps. Check the
[primary assignment](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-shards/#primary-shard)
immediately after the first mutation. Require the exact row through
the router and directly on east, including after config reactivation.
At that point verify the absence of a local copy on config. The
durable variant interrupts both primaries after the first insert and
flushes, before restoration. This model makes no claim about choosing
among multiple eligible primaries.

### Transactions on the second shard

The [remote transaction schedules](mongo80/shard_transactions.py)
use a private application database with one remote
[primary shard](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-shards/#primary-shard).
The router owns the placement decision. Both unsharded collections
exist before the transaction. No other client writes or moves them.
The two members have separate storage. The second member alone holds
the application documents.

Let D be the committed documents, indexed by database, collection
and identifier. The first statement binds a session and transaction
number and starts a private snapshot V of D. For each subsequent
statement use the same identity and apply its transition to V.
Inside reads see V. Outside reads still see D. Retain the latest
[recovery document](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L700-L714)
from that transaction. Include it on the terminal request to the
router on `admin`. Treat its contents as opaque.

The two collections each begin with a balance of ten on identifier
one. Optionally read the debit before changing it. Decrement by three
and add a credit of three under identifier two. Read both collections
inside and outside the transaction before deciding. Under the
[atomicity requirement](https://www.mongodb.com/docs/v8.0/core/transactions/#transactions-and-atomicity),
an acknowledged commit replaces D with V. An acknowledged abort
leaves D unchanged. Inspect both members in quiescence, then read
the credit in a second, read-only transaction with a fresh transaction
number. End the session only after its terminal command.

The C programs assign a separate database and check a collection
insert, a private read and a read after commit or abort. Check the
server ID, command database, request IDs, session state, recovery
token and terminal command independently. These schedules use one
writer shard and assume uninterrupted membership throughout.

### A snapshot across two primary shards

The [shared snapshot schedules](mongo80/shard_transactions.py)
place `origin` and `other` in different databases on distinct
primary shards. Run both orders. Each collection starts with one
document whose balance is ten. All application operations use
the same router. The manual requires a
[synchronized snapshot](https://www.mongodb.com/docs/v8.0/core/transactions/#snapshot)
across shards. Check it with an intervening outside write.

| Transition | Transaction view (origin, other) | Committed state (origin, other) |
| --- | --- | --- |
| Start at snapshot level and read origin | (10, 10) | (10, 10) |
| Outside client adds five to other and confirms it | (10, 10) | (10, 15) |
| Read other for the first time in the transaction | (10, 10) | (10, 15) |
| Optionally decrement origin by three | (7, 10) if written, else (10, 10) | (10, 15) |
| Read both inside and origin outside | unchanged | (10, 15) |
| Commit with majority after writing | closed | (7, 15) |
| Abort after writing or commit without writing | closed | (10, 15) |

The last two rows are alternatives. The outside update precedes the
transaction's first operation on its second participant. A late
snapshot would expose fifteen there. A commit that replaces an entire
snapshot could erase that outside update. Reject both results. Include
the latest recovery document on each terminal request. After it
returns, check the router and both members for placement and values.
Only one participant accepts transactional writes in this exercise.

### A transfer with two writers

The [transfer histories](mongo80/shard_transactions.py) use two
existing collections on separate primary shards, initialized as in
the shared snapshot histories. No concurrent writer or placement
change occurs. Start the transaction on the debit, at snapshot
level. Run once in each direction for each terminal command.

Write D for the balances visible outside and V for the private
balances. These transitions specify the
[atomic decision](https://www.mongodb.com/docs/v8.0/reference/command/commitTransaction/#atomicity).

| Event | D | V |
| --- | --- | --- |
| Decrement origin by three | (10, 10) | (7, 10) |
| Increment other by three | (10, 10) | (7, 13) |
| Read both inside and both outside | (10, 10) | (7, 13) |
| Acknowledged majority commit | (7, 13) | closed |
| Acknowledged repeat of that commit | (7, 13) | closed |
| Acknowledged abort instead of commit | (10, 10) | closed |

Both statements must modify one existing document. The last private
read supplies the opaque terminal token. Reuse it with the session
and transaction number on a
[repeated commit](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L335-L368)
using majority and `wtimeout` of 10,000 ms. Check the router and
the two stores after each acknowledgment. Require exact balances
and placement. A conserved total alone would admit a double transfer.
No reads are scheduled during commit. The
[visibility rules during publication](https://www.mongodb.com/docs/v8.0/core/transactions-sharded-clusters/#outside-reads-during-commit)
depend on read concern. Interrupted publication, concurrent writes
and process restarts require additional schedules.

### C driver transfer across databases

Use the same collection name in two databases on distinct primary
shards. Seed one document per database before using a public session.
Disable causal consistency so the selected snapshot level is the
only requested read concern. Set the
[transaction write concern](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_transaction_opts_set_write_concern.rst)
to majority. Release the caller's concern before starting. Check
starting state and no command or pinned router yet.

Run both [public updates](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_update_one.rst)
in order, followed by two private reads. Require one match and
one change per update. Check the selected database and router
on both handles, session identity, first-statement concern and
the new token on each successful callback. Match both halves of
each callback pair by request ID. On the terminal call check the
latest token and write concern. A public commit moves through the
[ending state](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L1291-L1301).
The [driver's token update](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cluster.c#L743-L752)
applies to this state. For each successful delivered commit, bind
the recovery document from its succeeded callback and check the
same value in the public reply. Follow the
[latest token rule](https://specifications.readthedocs.io/en/latest/transactions/transactions/#recoverytoken-field)
on explicit retry, including when the token changes to an empty
document. Keep the session and transaction number and apply the
retry timeout. Check state and router pin after each terminal
call. Destroy the session and read both balances independently.
Run both directions with commit or abort.

### Commit request and reply loss

The [transfer interruptions](mongo80/transfer_loss.py) exercise the
[C driver's retry loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L170-L254)
against the [transaction rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L335-L368).
Use two existing balances of ten and the same transaction as the C
transfer. Keep setup separate from the application session. A private
relay interrupts the first commit and optionally the automatic retry.
Each interruption either closes before forwarding the command or reads
the complete server reply, verifies it as a separate success and closes
before returning any bytes. The schedule is fixed before execution.

| First attempt | Automatic retry | Public result | Outside balances before explicit retry |
| --- | --- | --- | --- |
| Request lost | Delivered | Success | 7, 13 |
| Reply lost | Delivered | Success | 7, 13 |
| Request lost | Request lost | Unknown | 10, 10 |
| Request lost | Reply lost | Unknown | 7, 13 |
| Reply lost | Request lost | Unknown | 7, 13 |
| Reply lost | Reply lost | Unknown | 7, 13 |

Repeat in each direction. For one interruption disable ordinary write
retries. For two enable them. Require a stream failure for each
interruption. Pair each started callback to its completion and use a
new request id for the retry. Keep the session id, transaction number,
autocommit flag and latest recovery token. Use majority with a ten
second write concern timeout on every retry. Check the session's dirty
flag. A lost response cannot advance the client's recovery token even
if the relay received a complete success. After two failures require the public failure, the unknown commit
and retryable write labels, no transient transaction label, a cleared
pin and the committed client state. An explicit retry must succeed.
Read both balances again and require one transfer. The relay only
interrupts client traffic. It never intervenes between participants.

### Losing access to the first router

The [handoff programs](mongo80/transfer_handoff.py) use two private
router addresses and two separate primary shards. Require each router
to list both shards and identify itself on hello. A separate client
inserts both balances with majority acknowledgement. In the explicit
causal application session read each balance with majority concern
and check the operation time through both the callback and getter.
The second read carries the first operation time. Require the debit
to carry the second time as `afterClusterTime` with level `snapshot`.
Later statements omit read concern. This establishes the
[causal snapshot](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/)
before the transfer even if setup and the application choose distinct
routers. Verify that the session remains unpinned until the debit.

The transaction starts on whichever router the client selects. Check the first four
statements, the session's selected server id and the four recovery
tokens as in the two-writer case.

Allow the initial commit to run. Withhold the complete success reply
and deny the application access to the original router for the rest
of the history, including new greetings. These are
[client pin transitions](https://specifications.readthedocs.io/en/latest/transactions/transactions/#when-to-unpin).
Both voters remain online. The driver must attempt recovery through
the other router with the same identity and latest token. Bind the
new server id in the command callback. Independently count the actual
routes of the three commit attempts at the two relays.

Deliver the retry normally, interrupt its request or withhold its
successful reply. After success require a pin to the replacement.
After a second network failure require an unpinned session and an
unknown commit outcome. Read both balances, explicitly retry the
commit on the surviving route and read both balances again. Require
a single transfer and a pin to the replacement on final success.
Repeat in each direction. No router process is terminated by this
client-side experiment.

After successful recovery bind the token from that response. The driver
must copy it intact even if it is empty. The server predicate checks
the [empty token case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/transaction_router_test.cpp#L3405-L3425) separately.
Require `NoSuchTransaction` (251) in both callback and reply, the
transient transaction label, no unknown commit result and a zero pin.
For a [nonempty recovery token](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/txn_recover_decision_using_recovery_router.js#L595-L603)
require success. The public unconditional repeat-success prediction
remains visible on both paths. Verify both balances again even after
the empty-token rejection.

### Transaction accounting by role

The [accounting model](mongo80/shard_statistics.py) samples the
[router](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#mongodb-serverstatus-serverstatus.transactions.commitTypes)
and each [primary](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#mongodb-serverstatus-serverstatus.transactions.totalPrepared)
independently in a private idle cluster. Bind the starting values as
nonnegative BSON int64s. Each body statement targets one new shard.
Between statements require one additional open and inactive transaction
on the router, one start, unchanged active count, and one more contacted
participant and targeted request per statement. Do not prescribe the
number of internal requests for commit or abort.

| Body in order | Terminal command | Commit category | Participants at commit | Committed prepares per member |
| --- | --- | --- | --- | --- |
| Write | Commit | singleShard | 1 | 0 |
| Read, read | Commit | readOnly | 2 | 0 |
| Write, read | Commit | singleWriteShard | 2 | 0 |
| Write, write | Commit | twoPhaseCommit | 2 | 1 |
| Write, write | Abort | None | 0 | 0 |

Repeat with each member as the first participant. Once the terminal
command succeeds require the open counters to return to their starting
values and exactly one new commit or abort. Count one initiation and
success in the indicated category. Its cumulative successful duration
cannot decrease. Other categories must stay fixed. Verify the balances
through the router and on both members before the last member samples.
At each such sample require no pending prepare and no new prepared
abort. The model does not require a particular duration, coordinator
selection or an opportunity to observe the prepared state in flight.

### Transactional joins across shards

MongoDB 8.0 permits a transaction to use `$lookup` with a sharded
foreign collection. The [participant model](mongo80/participant_lookup.py)
starts with one chunk of accounts on the database primary. Split the
items at zero. Check that keys −7 and −1 remain on that primary and
that 1 and 7 reside on the second shard. Match each account's code
to the item key and return accounts in increasing identifier order.
All but the local control use the two positive keys.

Read the original join before starting the transaction. Increment the
first account's amount or the corresponding item's rank by three for
each indicated write. Require the in-transaction join to see those
changes. After an abort both changes disappear. Check the final join,
the two individual collections and the rows on each member.

| Operation before the join | Join target | Decision | Commit category |
| --- | --- | --- | --- |
| None | Local | Commit | `singleShard` |
| None | Remote | Commit | `readOnly` |
| Update item | Remote | Commit | `singleWriteShard` |
| Update account | Remote | Commit | `singleWriteShard` |
| Update item, then account | Remote | Commit | `twoPhaseCommit` |
| Update item, then account | Remote | Abort | None |

For the remote read-only case, commit an independent increment of
five to the item's rank between two joins. The outside join sees the
new rank. Both transactional joins see the original, as required by
the snapshot. Contact counts must advance by at least the number of
owners contacted. Count participants at commit only after a commit.
Require exact changes to the number of initiations and successes by
category. Keep this strict observation even though the router counters
are global. After a commit, also sample the selected category separately,
following the [release participant test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/txn_participant_adds_additional_participants.js#L8-L37).
Relative to the same baseline, its successful count must advance by one
and the participant count by at least the number of owners. Extend this
check to the two-writer case using the documented two-phase category.
A discrepancy in a fully decoded sample after the baseline still fails
that sample. Continue checking the decision and data because they consume
no values bound by the later samples.

Through libmongoc check all five remote cases, including
the pinned router, the explicit session and the use of the last
recovery token on the terminal command.

A separate internal connection to the account owner supplies the
router's snapshot time and the catalog's shard version. Require a
read-only reply with exactly one `additionalParticipants` entry.
That entry must name the foreign owner and mark it read-only. If a
term is present it must match the election term read from that
member. Commit on both participants with the same session and
transaction number. On the same internal connection bracket a
rejected read without read concern with two successful local reads.
The external router must omit participant metadata. The existing
direct single-owner reads and inserts still constrain an optional
empty array.

### Commit recovery on another router

After an acknowledged write transaction, explicitly retry its commit
on the other private router. The [four wire schedules](mongo80/routed_txn.py)
cover both directions with and without a leading read. Retain the
session, transaction number and last opaque token. Apply the
[retry concern](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L359-L368)
with majority acknowledgment and a timeout of 10,000 ms. Require
success and exactly the original committed contents on each router.
This exercises a change of destination permitted on
[commit retry](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L665-L672).
Both routers remain live.

Sample [commitTypes](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#mongodb-serverstatus-serverstatus.transactions.commitTypes)
after the first commit and again after recovery. Bind each listener's
own counters. Only the receiving router may count one new initiation
and success under `recoverWithToken`. Its cumulative successful time
may stay level or increase. Require every other value to remain fixed.
Apply the same rule to an explicit retry of a two-writer transfer after
process restart. Take a new baseline on the replacement router before
the retry. No counters carry across the restart.

These counters include work outside the caller's session. Follow the
[release metrics test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/router_transactions_metrics.js#L147-L165)
for every category and require the
[recovery increments](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/router_transactions_metrics.js#L504-L525)
only on the receiving listener. Unrelated activity fails the sample
even if the commit result itself passed. Never infer the session
responsible for an unexpected counter change from this view.
After a complete reply fails the second sample on a replacement router,
still check all six reads and close the session. Their addresses and
inputs were fixed before either sample. The failed sample and history
remain failures. A missing baseline, failed commit, malformed frame or
socket failure stops the history.

### Interrupting a two-shard commit

The [interruption schedules](mongo80/transfer_restart.py) put a private
transfer on the two members in each order. Read the transaction's
writes, confirm that both outside reads still see 10, and flush both
members while the transaction is open. Send the ordinary acknowledged
[commit](https://www.mongodb.com/docs/v8.0/reference/command/commitTransaction/)
with the latest token and majority write concern. Leave the connection
open without reading a reply. Request interruption of both voting
processes immediately, after 2 ms or after 15 ms, before stopping the
router. A delay samples a race. It provides no evidence of receipt,
vote, decision or acknowledgment.

Reopen the original stores, wait for writable primaries, check placement
and allow a [prepared transaction](https://www.mongodb.com/docs/v8.0/core/journaling/)
on each idle member while recovery runs. Require both pending counts
to reach zero within the harness observation window. Use a fresh
[snapshot](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/)
transaction across both databases and require a majority commit of
that reader with its own token. In debit and credit order the allowed
pairs are (10, 10) and (7, 13). The first read binds the alternative
for both reads. Reject a split, missing or repeated transfer. Two
independent local reads cannot establish this
[atomicity property](https://www.mongodb.com/docs/v8.0/core/transactions/).
Record the selected alternative for each passing schedule. Neither
outcome is required to occur at a particular delay.

### Interrupting a single voter

Repeat the [commit interruption](#interrupting-a-two-shard-commit)
in both directions with each delay, now stopping exactly one of the
two voting processes. Hold both stores and ports fixed. The other
voter must stay alive. Stopping the config member also replaces the
private router. Stopping the data member leaves the original router
running. The order of application statements does not identify which
participant coordinates the transaction.

Before the two flushes, run hello on both primaries and bind distinct
ObjectIds from [topologyVersion.processId](https://specifications.readthedocs.io/en/latest/server-discovery-and-monitoring/server-monitoring/#processid).
After restoring the selected process, require a fresh ObjectId there
and the original ObjectId on its peer. Check both nonnegative int64
counters without prescribing their progression. Require original
membership, placement, [resolution of prepared work](https://www.mongodb.com/docs/v8.0/core/journaling/)
and the same two possible outcomes in a fresh snapshot. A changed
process ID alone cannot establish that the transaction recovered.

### Known commit boundaries on durable Mako

Keep the [public interruption model](mongo80/transfer_restart.py) and
its two allowed outcomes. A supplemental storage experiment adds a
premise about Mako's private decision record. Only an instrumented
coordinator may establish it. The notification is a barrier on the
commit path, never a command response. Require the exact prefix of
the following sequence through the selected stop point.

| Last notification | Durable evidence at the stop | Required balances |
| --- | --- | --- |
| prepared | The remote writer saved its private vote. The coordinator has no commit decision. | 10, 10 |
| decided | The coordinator has synced the decision and its own write. Completion has yet to be sent. | 7, 13 |
| confirmed | The participant confirmed publication. The decision record still exists. | 7, 13 |

The first row uses Mako's presumed abort rule for an abandoned
coordinator. The other rows require completion exactly once from a
durable decision. These are implementation invariants that strengthen
the public atomicity check under additional premises. They make no
claim about MongoDB's internal storage protocol.

Repeat with the debit on each member. Keep the coordinator blocked
at the chosen barrier until the controller interrupts both processes
or just the config member. In either case the coordinator has
stopped. The table applies even if the remote participant survived.

For a data-only interruption the coordinator stays alive. Reopen
the data member before releasing the barrier. Require every remaining
notification through confirmation in order. In this schedule a restart
after the private vote does not abandon the coordinator. Require the
transfer in all three cases, including the first one. Reject a missing
or repeated notification and any attempt to resume a killed coordinator.

Use the ordinary durable executable for each replacement and keep
the same store paths and member addresses. Check the entire locked history, including
the observer's majority commit, before checking the selected outcome.
Report the initial coordinator identity and standard binary identity
separately. Keep these runs out of ordinary deployment totals.

### Recovery of a two-shard transfer

The [restart schedules](mongo80/shard_transactions.py) reuse both
transfer directions. In each history stop at exactly one boundary,
after the outside reads but before either terminal request, after
acknowledged abort or after acknowledged majority commit. Require
a successful non-locking [flush](https://www.mongodb.com/docs/v8.0/reference/command/fsync/)
on each member and no later application writes. Interrupt the
deployment. Reopen both stores at their original addresses and
wait for both writable primaries and a fresh router. Check listing,
membership and both database assignments without taking any action
to rebuild them.

Only the committed boundary may recover balances (7, 13). The open
and aborted cases must both recover (10, 10). Verify exact values
and placement before any retry. The client retains the session UUID
for cleanup. Only after a commit may it retain the last token across
restart and repeat completion on the replacement router. Require
the same transaction number, token and majority retry options as
above, then repeat all six data checks. This exercises
[outcome recovery](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L700-L714)
after a confirmed decision. The schedules do not interrupt a
commit in flight.

### Unsharded collection movement

The [movement histories](mongo80/collection_move.py) each own a
two-shard cluster. The config shard is the primary of a fresh database
and holds two ordinary collections with overlapping identifiers. Issue
[moveCollection](https://www.mongodb.com/docs/v8.0/reference/command/moveCollection/)
for just one namespace, with east as the recipient. Hold the initiating
socket separately. On the same router observe one active command for
the full namespace with at least one second of elapsed time. Only an
empty exhausted cursor permits another poll. Reject a closed socket
or early reply before the scheduled commands.

Insert id 8, increment id 1 and delete id 5 through the router during
the operation. Require the acknowledgments. In the cancellation
history use [abortMoveCollection](https://www.mongodb.com/docs/v8.0/tutorial/stop-moving-a-collection/)
on admin. Require success there and failure of the initiating command.
In the completion history require success and at least 300,000 ms
between dates on the same router. Check the moved namespace's record
in config.collections. The transport budget is ten minutes.

Keep the database primary and sibling owner fixed. Check
[the projected shard](https://www.mongodb.com/docs/v8.0/tutorial/move-a-collection/)
using $collStats. On completion require east for the moved namespace.
After a cancellation require the original owner. Check both members'
ordinary namespaces in this quiescent profile, the routed sorted
contents including all three concurrent effects, duplicate rejection,
a new update and a descending cursor crossing a batch boundary.
Physical temporary records outside the application namespace are
outside this check. The explicit clock requirement applies only to
completion. This profile excludes custom indexes, encryption,
cross-database dependencies and interrupted transfer recovery.

The recovery variant extends a completed move. Flush each member
with [fsync](https://www.mongodb.com/docs/v8.0/reference/command/fsync/),
interrupt both processes and use their original directories and ports.
Wait for both primaries and a new router. Issue no new membership,
assignment or movement requests. Require the [placement entry](https://www.mongodb.com/docs/v8.0/reference/config-database/),
primary and two distinct collection owners to survive. Read all rows
again. Insert id 9 through the router and check each member separately.

The C variant starts with a fresh assignment and a populated collection.
Monitor [mongoc_client_command_simple](https://mongoc.org/libmongoc/2.6.1/mongoc_client_command_simple.html)
on the application database for each owner check and on admin for the
move. Give the move a ten-minute socket budget. Require a single
move event, success and the new owner before using fresh handles to
the same namespace for a multi-batch read, update, delete, count and final read.
The independent wire histories measure elapsed time and residence.

### One interior chunk on a second member

The [interval model](mongo80/partitions.py) uses scalar integer keys.
For ascending cuts, the index of the owner is the number of cuts
less than or equal to the key. Splitting copies the existing owner to
both new intervals. A move changes one entry of the owner list. The
global document set stays fixed. See the
[partitioning rules](https://www.mongodb.com/docs/v8.0/core/sharding-data-partitioning/).

Start on the chosen primary with the balancer stopped, insert the
initial rows, shard on the ascending identifier and split at 20
and 0. Read the UUID for this namespace and use it to retrieve the
[chunk records](https://www.mongodb.com/docs/v8.0/reference/config-database/).
Check both an unknown destination and a move to east. Run the
[two selectors](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
on separate clusters, one using exact bounds and one using equality
at 0. Request blocking deletion and observe only writable primaries.
Only keys in [0, 20) may appear on the recipient. Require both
the catalog and member reads to show this partition.

Exercise each side of both cuts. Keep keys fixed across updates.
Check single inserts, repeated identifiers and deletes on each owner.
The [router](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-query-router/)
must return the result of applying each logical query once to the
union. Check a descending interval, a projected sort with global
skip and limit, and a cursor with three batches in ascending order.
Tie breaks use the unique identifier. Repeat after writes.

### Successive blocking chunk moves

The [successive transfers](mongo80/partition_moves.py) start with one
chunk or the three intervals above. Use [moveChunk](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
on the router with an equality on the shard key and `_waitForDelete`
enabled. Keep balancing stopped. The first transfer into an empty
namespace uses only the identifier index. A populated recipient must
keep all its existing rows when it receives a neighboring range.

* Move the two outer intervals in either order after moving the
  interior. At each step, check the complete map, sorted resident rows
  and their routed union. Each current owner must expose the original
  [collection UUID](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/).
* With no application writes, create a secondary index on each owner
  separately. The negative case tries the move while only the donor
  has this index. The command's index requirement calls for failure,
  an unchanged map and unchanged rows. Build the same index on the
  existing recipient and repeat the identical command. Require success.
* Flush and reopen both members after two moves in the recovery case.
  Reuse the original UUID. Recheck placement and indexes before the
  last move. Once east owns all chunks, update a row there while config
  remains primary. [Move the database primary](https://www.mongodb.com/docs/v8.0/reference/command/movePrimary/)
  and check an insert. No local physical copy is required when all
  of a shard's ranges have moved.

The schedules do not include concurrent writes, reverse transfers,
replica elections or a change to the shard key.

### Initial index builds for moveRange

The [indexed range histories](mongo80/partition_indexes.py) stop the
balancer and install a nonunique rank index on the only owner. Some
cases also install a TTL index over an absent field. Move a full chunk,
its interior, a range without documents or a range with one inferred
bound. The [range migration procedure](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#range-migration-procedure)
requires the new destination to build missing indexes before copying
records. Verify the original collection identity, the entire index list
and TTL settings at each owner. Check the complete routed result and
physical recipient rows without assuming immediate donor deletion.

Read nonnegative ranks on the recipient using both forms of
[find hint](https://www.mongodb.com/docs/v8.0/reference/command/find/).
Insert via the router and repeat both reads. Then change one indexed
rank to a negative value and require the record only in the unfiltered
results. In one case move two neighboring intervals, flush both members
and restart before the mutations. The [moveChunk index precondition](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/#indexes)
for an existing recipient has its own checks. Concurrent builds and
partial indexes remain outside this profile.

### Manual moves while migrations are disabled

The [rolling index procedure](https://www.mongodb.com/docs/v8.0/tutorial/build-indexes-on-sharded-clusters/)
requires a stable set of owners while migration permission is off.
The [admission schedules](mongo80/partition_admission.py) use a stopped
balancer and a registered recipient. Disable migrations on one sharded
namespace. Require a failed manual move and an unchanged partition
map and routed read. Restore permission and repeat the identical
request. Check a point, exact bounds, an interior subrange and a
neighbor of previously moved data. One schedule reopens the members
before the blocked move. Another transfers a second collection while
the first remains protected. No error number or cleanup time for an
aborted copy is prescribed.

With permission enabled, check the [moveChunk concern requirement](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
on a distinct destination. With `_secondaryThrottle` true require
success for `w` equal to one or majority. A request for two
acknowledgments exceeds each shard's one vote. Require a
[command error](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/move_chunk_wc.js#L78-L111)
and unchanged ownership. The
[release option tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/request_types/migration_secondary_throttle_options_test.cpp#L184-L202)
discard the migration concern if throttling is absent or disabled.
Exercise both [flag spellings](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/commands/cluster_commands.idl#L133-L152)
and separately test the manual's requirement for explicit enablement.
After every attempt inspect the boundaries, ownership, catalog
and exact data on each member and through the router.

### Cleanup after manual migration

Use [equal-width records](mongo80/partition_cleanup.py) and stop balancing.
With [moveChunk](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
the default and explicit false values of `_waitForDelete` permit
asynchronous deletion. With true the selected donor range must be
clean by the reply. The [moveRange](https://www.mongodb.com/docs/v8.0/reference/command/moveRange/)
case cuts out the interior interval from 1 inclusive to 11 exclusive.
The [range cleanup procedure](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#asynchronous-range-migration-cleanup)
also applies to that transfer.

At every placement, require the original UUID and all boundaries.
Read the ordered union through the router and just the moved rows
directly on the recipient. Check the result again after updating a
moved record and adding one. Do not count retained copies in the
routed read. Within the donor's delay, account for all pending
intervals independently of its remaining live ranges. A blocking move
of a different chunk leaves earlier pending intervals subject to their
own minimum delay.

In separate short-delay cases, reduce the donor delay to 15 seconds
before the transfer and increase it to 240 after publication. Wait
for [cleanupOrphaned](https://www.mongodb.com/docs/v8.0/reference/command/cleanupOrphaned/).
Require at least 15 seconds on that donor's clock, no remaining
orphans and unchanged live records. No open cursors, simultaneous
writes, stepdowns or additional namespaces participate.

### Physical distribution on a pair of shards

The [distribution checks](mongo80/partition_distribution.py) run
[$shardedDataDistribution](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/shardedDataDistribution/)
from the admin database and select one application namespace.
For each owner, take the rows assigned to its intervals, count them
and sum their uncompressed BSON sizes with the independent
[size model](mongo80/statistics.py). Do the same for physically retained
rows after ownership changes. Match shard entries in any order with
exact multiplicity. Under the 8.0 rule, a database primary with
neither chunks nor orphaned rows has no entry.

For each sample in this suite run
[the storage statistics stage](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/sharded_data_distribution.js#L9-L23)
on the corresponding members. Check the physical count, exact total
bytes and orphan count against the model. If the mean is fractional,
allow only the exact quotient or an adjacent whole byte. The manual
does not specify a rounding direction. Bind the checked mean to
this sample of this member. The [8.0.38 calculation](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/sharded_data_distribution.js#L43-L66)
multiplies that mean by the respective owned and orphan counts.
Check these products as integers. Independently compare both reported
fields with the exact BSON sums. Uniform labels force both predictions
to agree. No statistic selects a request or supplies fixture data.

* After blocking deletion, expect zero orphan counts and bytes.
  Exercise shared and sole ownership. Remeasure after updates that
  change a string's UTF-8 length, inserts, a delete and a primary move.
* During automatic evacuation, keep an immutable copy of the original
  donor rows in the model. They count as orphans on config and as
  owned data on east. A new insert only changes east. Read the donor
  clock before enabling balancing and again after the measurements.
  Reject negative elapsed time and observations at or beyond the
  [900-second minimum](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.orphanCleanupDelaySecs).

The profile uses ordinary records, no open cursor at handoff and no
unclean shutdown. The manual warns that statistics can drift after a
crash. A recovery claim needs separate checks.

### Moving a range inside an existing chunk

The [interval histories](mongo80/interval_moves.py) instantiate
the small [moveRange examples](https://www.mongodb.com/docs/v8.0/reference/command/moveRange/)
on an ascending integer identifier. Start with a finite chunk
covering [0, 100) and less than 128 MiB of data. A supplied minimum
selects its containing chunk. A maximum supplied alone selects the
chunk containing values immediately below it. Fill a missing endpoint
from that chunk. Reject model inputs that cross its bounds or give
an empty interval. The eight examples cover both endpoints,
the lower endpoint alone and the upper endpoint alone.

Introduce a cut for each interior endpoint, preserve existing cuts
and give just the selected interval to the recipient. Require the
original UUID and all resulting intervals. Check the recipient
directly and the complete sorted union through the router.
Increment the rank of the document at each endpoint and repeat
both checks. The identifier stays fixed. This profile makes
no assertion about physical donor cleanup. The C history submits
the interior [10, 30) move and reads through two cursor continuations.

### Writes spanning both owners

The [mixed batch histories](mongo80/partition_batches.py) start with
the same partition. Each operation has an explicit integer identifier.
Index each item in the submitted batch before choosing its owner.
The [insert](https://www.mongodb.com/docs/v8.0/reference/command/insert/)
has conflicts on different owners at positions 2 and 5. Ordered
execution, including the default, must stop at 2 with two insertions.
Unordered execution must insert five documents and return errors at
both positions. Compare the latter error array as a multiset. Both
conflicts refer to preexisting keys so scheduling cannot change the
successful documents.

For updates combine the counts for two changed matches, a no-op,
two upserts at positions 1 and 4 and a miss. Require n equal to 5
and nModified equal to 2. Five delete statements include two misses.
Require n equal to 3. Recheck both members between commands. Include
document sequences as well as arrays in the command body.

The C histories set up the split and migration through the router.
Require a single monitored insert command for the small mixed batch,
the applicable insertedCount and the original item errors from
[mongoc_collection_insert_many](https://mongoc.org/libmongoc/2.6.1/mongoc_collection_insert_many.html).
Check the resulting global order through a cursor. This profile
excludes retries, transactions and a failure during dispatch.

### Atomic writes on a range owner

For [these histories](mongo80/partition_atomic.py), direct equality
or a single `$eq` on the full integer identifier identifies one
owner. The [findAndModify command](https://www.mongodb.com/docs/v8.0/reference/command/findAndModify/#sharded-collections)
must test the remaining predicates on that owner before changing
anything. Exercise 0 at the lower end of the moved interval and 20
at its exclusive upper end. Read both members after every command.

At each cut check an increment with its original image, a projected
postimage, a conditional miss, an upsert on a new nearby key and a
replacement preserving that key. Remove the document at the cut and
repeat to require a miss. Check the upsert identifier, match status,
the unchanged owner map and an ordered union. The C version submits
the same operation forms using stored collection handles. Moving a
document to a different shard by modifying its shard key, queries
without full equality, retry deduplication and multi-shard
transactions remain outside this profile.

### Counts and groups across range owners

The [reduction model](mongo80/partition_reduce.py) checks disjoint
residence after blocking cleanup and again around a two-store
restart. Use the union of owned rows for the following operations.

* For a nonempty predicate with `n` matches, [count](https://www.mongodb.com/docs/v8.0/reference/command/count/)
  starts with `max(n - skip, 0)` and caps that at a positive limit.
  A zero or absent limit leaves the result uncapped. The history
  excludes orphaned records and metadata-only estimates.
* [Distinct](https://www.mongodb.com/docs/v8.0/reference/command/distinct/)
  returns an unordered set. Flatten an array by one level and
  deduplicate across owners. For top-level fields we derive the
  missing-value case from field/value pairs and the [field presence
  definition](https://www.mongodb.com/docs/v8.0/reference/operator/query/exists/).
  An absent field supplies no value. Explicit BSON null is one
  value. No inference about missing nested array paths is required.
* Evaluate the read pipeline on the logical collection. For
  [group](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/group/)
  combine each rank's cardinality and identifier sum across both
  owners. Sort by decreasing count with rank as the tie breaker.
  Additional programs check an empty count and a global selection
  window followed by projection. Check the C driver's [count
  pipeline](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-collection.c#L564-L595)
  including the zero returned for no group. The pipeline profile
  excludes foreign namespaces, indexes, diagnostics and writes.

### Growth after a range move

The [growth histories](mongo80/partition_growth.py) move the interval
`[0, 1000)` to east and then write to both owners, first east on
one deployment and first config on another. An acknowledged insert
extends the logical collection. The amount of data copied at move
time imposes no bound on later [find](https://www.mongodb.com/docs/v8.0/reference/command/find/)
results.

For a row-count test add 281 distinct keys on each side. For a
byte-count test add five 1 MiB ASCII fields per side. After each
write read back the last document in full and the entire projected
collection in identifier order. Then sort the union by descending
rank and ascending identifier, discard the requested prefix, limit
the survivors and expose only identifiers. Include a bounded
descending interval across both owners. The final catalog check
must still see the original UUID and split. A C driver history
drains 566 rows using batches of 61. These sizes deliberately avoid
ambiguous exactly-full final batches.

The contract constrains the client-visible order, fields, counts
and continuation handles. It leaves internal fetch sizes and the
location of intermediate sort work to the implementation. The
deployment stays quiescent during each query. These checks make no
claim about a consistent read during concurrent relocation.

### One unavailable range owner

The [loss histories](mongo80/outage.py) use the same split. First
check a complete query, flush the data member, close test sockets
and interrupt only that process. Keep the config member and router
live. Require a successful read and an increment at 20 on the
[available shard](https://www.mongodb.com/docs/v8.0/sharding/).
A read of 0 and a broadcast read with the default policy must
each return a command error with no cursor. The transport budget for
an outage read is two minutes. A timeout fails the history.

For a broadcast [find](https://www.mongodb.com/docs/v8.0/reference/command/find/)
with allowPartialResults set to true, require all five available rows
in order, including the edited row. The cursor must be exhausted
and carry partialResultsReturned set to true. A successful empty
reply, an unmarked subset and stale remote rows all fail.

On a persistent target reopen only the interrupted member from its
own directory at its previous port. Check its identity and primary
state before querying 0 through the router again. Require the full
union, no positive partial flag, the original collection UUID, the
same chunk boundaries and owners, and exclusive residence of all
eleven rows. Election of another member of the affected set remains
outside these histories.

### Cursor batches during shard loss

The [cursor histories](mongo80/cursor_outage.py) use two disjoint
sets of identifiers and a total ascending order. Bind the returned
64-bit handle on every open batch. Send `allowPartialResults` only
on [find](https://www.mongodb.com/docs/v8.0/reference/command/find/).
The permission governs [getMore](https://www.mongodb.com/docs/v8.0/reference/command/getMore/)
for the life of that cursor.

- Stop the second member before the find. Require the five available
  rows over three batches, each with `cursor.partialResultsReturned`
  set to true. Exhaust the handle on the last batch. A new query
  targeting only the available range must have a complete result.
  Restore the voter on persistent storage and require a fresh complete
  scan of all eleven rows.
- With both members available, request a first batch of zero or one.
  Flush and stop the second member before a single large continuation.
  A router that has already buffered all results can return the complete
  remainder without marking it partial. Otherwise require an error
  without a cursor for the default and explicit false policy. With
  permission, require a marked partial batch that includes every
  remaining local row. Of the stopped owner's ordered rows, accept
  only a prefix received before the loss. Reject a gap, a duplicate,
  an out-of-order row or a positive marker on the healthy first batch.

The last case checks the observable result. A complete buffered
continuation establishes no new contact with the unavailable shard.

### C driver iteration with a missing owner

The [client histories](mongo80/cursor_outage_client.py) use separate
clients for routed setup, a direct flush of the second owner and
application iteration on the router. Pass only `{fsync: 1}` to the
direct admin helper. On this [direct replica connection](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection.md#L794-L810),
[libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L765-L799)
adds `$readPreference: {mode: "primaryPreferred"}` to the monitored
OP_MSG command. Require that field and no inherited concerns. Validate
all setup calls and the flush before stopping the data process.
Keep retries disabled. Open
one [find cursor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_find_with_opts.rst#L111-L130)
with batch size two. Require no command and a zero ID before the first
advance.

With partial results enabled, check the three available documents
across two batches. Copy the [successful reply](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_apm_command_succeeded_get_reply.rst#L11-L25)
during each callback. Require the marker inside both cursor documents.
Bind the first server ID, match it to the cursor getter and getMore
command, and require zero after the final batch. The second row comes
from the buffer without a command. No permission field may appear
on getMore.

With the option absent or explicitly false, require the exact find
policy, a failed first advance with no row, no command success callback
and a [cursor error document](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_cursor_error_document.rst#L23-L40).
An empty document from a socket timeout cannot satisfy that check.
Release the cursor without an extra command in all three cases.

### Shard loss between C cursor calls

In the three later [C histories](mongo80/cursor_outage_client.py),
complete setup and flush both before reading. Keep the owner available
for a sorted first batch of one. Require a live ID, the document with
key −1 and no positive partial marker. Check the same ID through
the public getter. [Set the batch size](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_cursor_set_batch_size.rst#L18-L27)
to ten and read it back without issuing any commands.

Only after these checks pass, stop the private owner of [0, 20).
The adapter issues one C call at a time over a private local socket
pair. The application, router connection and cursor remain open.
The next advance starts one getMore using the bound ID and the
updated size. No permission field belongs on this command.

Check the [continuation](https://www.mongodb.com/docs/v8.0/reference/command/getMore/#output)
and all rows returned by subsequent calls to
[next](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_cursor_next.rst#L20-L36)
as a single outcome. Reuse the [wire alternatives](mongo80/cursor_outage.py)
for a complete buffer, an authorized subset or rejection when the
option is absent or false. In each success branch the callback and
iteration must give the same ordered sequence, the handle must be
zero and the cursor error check must be clean. A rejected getMore
requires no successful reply, no rows, a diagnostic and a server
error document. Cursor release during adapter teardown falls outside
the observation interval.

### Index requests with an unavailable owner

The [index outage histories](mongo80/index_outage.py) start with
matching ready catalogs on two populated owners. Flush and stop the
second owner. Require the router to report failure when asked to
build or drop a rank index on both. The [sharding availability rule](https://www.mongodb.com/docs/v8.0/sharding/#high-availability)
still permits access to the live owner. Check a routed read at 20
and a direct listing there. The identifier and the unrelated label
index must survive. Accept either state for the rank index on that
owner because a [partial build](https://www.mongodb.com/docs/v8.0/core/index-creation/#sharded-collections)
can leave inconsistent indexes. A network timeout fails the check.

Persistent cases restore the original voter and check that its own
catalog still matches the last flush. Request the rank definition
through the router to [build any missing copy](https://www.mongodb.com/docs/v8.0/tutorial/manage-indexes/#find-inconsistent-indexes-across-shards)
before retrying a removal. Check both physical lists, router listings,
consistency, collection UUID, chunk boundaries and all rows. Stopping
a member before dispatch leaves interruption during a build open.

### Shard key admission and balancing

The [placement model](mongo80/placement.py) adds an optional shard key
and a collection chunk size to the application catalog. Shard an empty
collection by installing a supporting index when absent. Require an
existing supporting index for a populated collection. Uniqueness on a
ranged key requires a unique index and affects the outcome of later
inserts. Reject a unique hashed key, zone presplitting with no zones and
omission of simple collation on a collection with a non-simple default.
No prior `enableSharding` call is necessary. Names chosen for automatic
indexes stay opaque. Check the index keys independently of catalog order.

For a rejected presplit on an empty collection, [the index prerequisite](https://www.mongodb.com/docs/v8.0/reference/command/shardCollection/)
can precede sharding. Its ordering relative to zone validation and
rollback is unspecified. Require
[31387 for a hashed key with no zones](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/compound_hashed_shard_key_presplitting.js#L109-L115).
Score the stronger unchanged-index prediction separately.
Require the prior catalog or exactly one new
supporting index. After a successful range request, the range key must
be indexed. A possible hashed index must agree across both observations.
These paired alternatives can straddle one unconditional command without
handles or a restart. All requests are fixed before evaluating either
observation.

In a settled collection with a single owner and no migration, the
filtered [distribution stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/shardedDataDistribution/)
reports ownership of every live row, the sum of uncompressed BSON bytes,
no orphans and zero orphan bytes. For flat, equal-sized integer records
compute this sum with the [logical size model](mongo80/statistics.py).
Accept a nonnegative metadata count when requested
from `$collStats`. Require one shard's index statistics with access and
time fields. Require empty, exhausted consistency cursors in a fresh
cluster, database and collection with no known anomalies.

The [histories](mongo80/placement_cases.py) set a per-collection chunk
size, preserve it through unrelated changes and reset it to the global
128 MiB default with zero. The [release declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/request_types/balancer_collection_status.idl#L37-L54)
uses [safeDouble](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/basic_types.idl#L93-L102).
Check the exact numeric size on the wire and through libmongoc.
Independently require an integer as prescribed by
[balancerCollectionStatus](https://www.mongodb.com/docs/v8.0/reference/command/balancerCollectionStatus/).
The `enableBalancing` option is scoped to
[8.0.10 and later](https://www.mongodb.com/docs/v8.0/reference/command/configureCollectionBalancing/).
With the cluster balancer running, admit a namespace to new rounds only
if both collection balancing and migrations are enabled. Preserve each
switch across changes to the other one. Check migration commands and
ownership on the wire. Round selection is an internal invariant tested
separately. On isolated deployments require off and full modes after stopping
and starting the balancer, allowing either round flag and a nondecreasing
count during one lifetime. The tests do not establish that any migration
or merge happened, validate anomalous catalogs or measure lock latency.

### Zoned and manual ranges

Use a fresh deployment for each [zone membership or balancer
change](mongo80/range_cases.py). A registered zone belongs to the
config shard and can own any number of disjoint intervals. Each interval
is `[low, high)` over a single ascending integer key. A candidate
`[a, b)` overlaps exactly when `a < high` and `low < b`. A null zone
[removes only an exact pair](https://www.mongodb.com/docs/v8.0/reference/command/updateZoneKeyRange/).
When no pair matches, leave the reply status open and test preservation
by trying to remove the last shard association. Keep the association
until every referenced range is gone. Confirm membership using
`listShards` and data ownership through a filtered distribution query.

The [chunk model](mongo80/ranges.py) starts without interior boundaries
on a fresh empty ranged collection. Stop the balancer, which also stops
automatic merging. Split at an explicit point or at the median of an
odd number of distinct equally sized records within the selected chunk.
On merging a contiguous run, retain the endpoints and discard all
interior boundaries. Probe their presence through later merges. A failed
request must leave data unchanged. The C command path covers successful
membership changes, exact removal, splitting, merging and final reads.

The [split-by-bounds programs](mongo80/range_cases.py) bind the
collection UUID independently of chunk queries. The metadata must
first show a single range with MinKey and MaxKey endpoints. Reject
a median split on empty input. Insert five equally sized rows.
Order their [published index keys](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/hasher_test.cpp#L180-L226)
as signed int64 values. The two examples have respective middle keys
4854801880128277513 and 1143184177162245883. These constants are known
before the first request. Verify each value through an aggregation
as well as checking both chunk boundaries through the catalog.

After a [split](https://www.mongodb.com/docs/v8.0/reference/command/split/)
by current bounds, require exactly two ordered intervals meeting at
the specified median. The [original bounds now span two chunks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/compound_hashed_shard_key_sharding_cmds.js#L64-L78)
and must fail to select one. Verify the same two intervals, merge
them and require the initial range, owner, document count and data.

On a single hashed range check the documented
[exact bounds](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/clear_jumbo.js#L84-L107)
and verify the data and ownership. The
[public IDL](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/commands/cluster_commands.idl#L85-L104)
forbids selection by `find` on this key. Retain a mandatory
rejection even when the range has no jumbo label.

Only the no-neighbor case of `mergeAllChunksOnShard` is included.
The [mergeability conditions](https://www.mongodb.com/docs/v8.0/reference/command/mergeAllChunksOnShard/)
also depend on migration history. Actual eligible coalescing, hashed
jumbo clearing, compound keys, reassignment, zone setup before sharding,
multiple localities and automatic migration remain open.

### Clearing an indivisible range

The [two-shard schedules](mongo80/jumbo.py) start on fresh clusters with
no zones. Stop balancing and disable automatic merging on a new ranged
collection. Choose a 1 MiB range size and split at 4 and 5. Put sixteen
distinct documents with the same shard key 4 into the middle interval.
Their payloads alone total 4 MiB. The other shard is empty. The difference
exceeds the [three-range migration threshold](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#migration-thresholds).
The default document count limit is exceeded and the records cannot
be separated by a shard key split.

1. Bind the collection UUID. Identify the interval by UUID and lower
   boundary. Require the original owner and exact upper endpoint on each
   observation. Start the balancer and wait for a jumbo label.
2. Stop balancing and require the label again. Reject either nonmatching
   bounds or simultaneous selectors and confirm the label survives.
3. [Clear the label](https://www.mongodb.com/docs/v8.0/reference/command/clearJumboFlag/)
   by exact bounds or by equality at the inclusive lower endpoint. Check
   the unmarked interval before any further balancing. In the equality
   case, restart balancing with the same data. Require the label to
   [return on another migration attempt](https://www.mongodb.com/docs/v8.0/tutorial/clear-jumbo-flag/)
   before clearing by bounds.
4. Read every document including its payload from the router and the owner.
   The other shard must have no copies.

The private observation uses the boolean `jumbo` in `config.chunks`.
Absent or false indicates an unmarked range. The manual describes the
label in shell status and the UUID join in the catalog. The representation
of the flag is a diagnostic assumption of this profile. No schedule writes
config metadata directly. A 120-second timeout stops the observation with
no credit for a successful clear. It imposes no server timing requirement.

Two persistent schedules interrupt both members after successful direct
flushes. Stop balancing before the interruption. One schedule retains
the label and then clears it after restart. The other clears it before
the two flushes. Require a stopped balancer with no active round after
restart and join the namespace to its original UUID. Observe the same
endpoints, owner, flag state and documents without another assignment,
split or insert. A new balancer process may reset its round counter.

### Oversized ranges with neighboring records

An interval can be indivisible even when the collection has multiple
shard key values. Repeat the stopped, marked and cleared observations
with one small document at key 3 or 5. Neither belongs to the
[half-open range](https://www.mongodb.com/docs/v8.0/core/sharding-data-partitioning/)
`[4, 5)`. There are now 17 documents. The 16 documents in the middle
interval still exceed the [migration limit](https://www.mongodb.com/docs/v8.0/reference/limits/#mongodb-limit-Maximum-Number-of-Documents-Per-Range-to-Migrate)
because `16 × 4 MiB > 2 × 1 MiB × 17` using just the payload bytes.
After clearing by bounds, read all 17 through the router. Filter for
key 4 and check both members and the router. The small interval is
free to migrate. Never assume it remained at its original owner.

Independently, stop balancing before creating the same three ranges.
Spread 16 payloads evenly across keys 3 and 4 on one shard. With no
zone, defragmentation or draining work, the only candidate for the
[first violation](https://www.mongodb.com/docs/v8.0/reference/command/balancerCollectionStatus/)
is `chunksImbalance`. The command page refers to a migration threshold.
Use its [linked definition](https://www.mongodb.com/docs/v8.0/core/sharding-balancer-administration/#migration-thresholds)
in bytes. The collection occupies just over 4 MiB. With all records and
boundaries unchanged, set the range size to 1, 2 and 1 MiB in sequence.
Check a violation, compliance without a violation field, then the same
violation. On each reply check the size and its integer encoding
separately, including when the collection is draining.

### Metadata consistency diagnostics

[checkMetadataConsistency](https://www.mongodb.com/docs/v8.0/reference/command/checkMetadataConsistency/)
selects catalog rows in the named scope. For a collection diagnostic the
namespace is the subject of the check. Running the diagnostic must not
require a valid data routing table. Read a committed catalog snapshot.
For each inconsistency return a type, a description and the documented
details, including the namespace. Keep this diagnostic read-only.

The [offline model](mongo80/metadata_checks.py) covers ordinary one-field
ascending keys and integer bounds on a single config shard. Treat chunks
as half-open intervals. Their union must cover the full key space. Report
overlapping pairs, missing endpoints and gaps. Zones can be disjoint.
If the fields of a bound disagree with the shard key, report the shape
error before reasoning about order. Check local identity, existence and
index compatibility separately. The published invalid-key example uses
an unsharded collection tracked with the key `{name: 1}`.

Two failure conditions make the distinction between a diagnostic
and a data operation visible. For a sharded collection with no chunks,
require [MissingRoutingTable](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/missingroutingtable/)
with the registered UUID. For a tracked unsharded collection with more
than one chunk, report
[TrackedUnshardedCollectionHasMultipleChunks](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/trackedunshardedcollectionhasmultiplechunks/)
with the UUID and actual count. Both cases require a result cursor.

The [field inventory](inventory/inconsistencies.jsonl) links all 18 result
formats to definitions. Thirteen have single-shard synthetic state
checks. The [distributed model](mongo80/metadata_cluster.py) adds five
more. A sharded namespace without a database registration is
[hidden](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/hiddenshardedcollection/).
Report its catalog identity and key. A missing local routing entry must
identify the owning shard and collection UUID. An unsharded collection
off its primary is [misplaced](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/misplacedcollection/)
unless it has been moved there. Report the local UUID. For the
[option mismatch](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/collectionoptionsmismatch/)
fixture, group members, including a separate config server, by their
boolean capped setting. None of these damaged states is created by
writing config metadata on a live deployment.

### Cross-shard index diagnostics

The [index schedules](mongo80/metadata_indexes.py) move a populated
interval between two fresh single-member shards. Stop the balancer
before the move. Use local public index commands on each private
member to create the [documented intermediate states](https://www.mongodb.com/docs/v8.0/tutorial/manage-indexes/#find-inconsistent-indexes-across-shards)
of a rolling index build. The fixture is quiescent. Each build
finishes before the next action. No user document has the expiry
field. Check the local index inventory after each change.

* Compute the union of names across shards owning at least one chunk.
  Return one [InconsistentIndex](https://www.mongodb.com/docs/v8.0/reference/inconsistency-type/inconsistentindex/)
  per inconsistent name when `checkIndexes` is true. Require the
  namespace, index name, set of missing owners and a list of differing
  properties. The TTL example selects both distinct integer
  `expireAfterSeconds` values as key and value pairs. Array order is
  immaterial. Multiplicity matters.
* Check a missing secondary index in both directions, with and without
  the TTL conflict. Check collection, database and cluster scope.
  Default and explicit false skip cross-shard index comparison.
* Build the missing index. When TTL values differ, drop the longer
  one, observe the missing copy, and rebuild it with the shorter TTL.
  All three scopes must be clean. Recheck data placement and chunk
  boundaries. The selected domain uses ordinary ascending indexes
  and TTL values present on both copies. Other index property
  conflicts and live catalog corruption require separate coverage.

### Index builds on two owners

The [router programs](mongo80/owner_indexes.py) start with records on
each shard. For [createIndexes](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#output),
require a successful raw entry for every member building an index.
Bind each entry to a distinct known member by its address and require
a nonempty, distinct label. Leave the choice between the logical shard
name and replica set name open. Validate any reported before and after
counts. No member may report creating the existing collection.

Exercise one index, two in a single command and an expiry index whose
field is absent in all records. [Repair a missing definition](https://www.mongodb.com/docs/v8.0/tutorial/manage-indexes/#find-inconsistent-indexes-across-shards)
in each direction. The unchanged member may omit its entry. Require
the original counts if supplied. Repeat each request and verify both
physical lists, the router list, a fresh consistency check, placement
and all rows. In one case flush and reopen both owners and verify the
indexes before retrying.

The [C model operation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_create_indexes_with_opts.rst)
requires one monitored build for two explicit names, a result from
each member, the index cursor and a sorted read. The selected cases
assume a quiescent namespace and successful nonunique builds. They do
not establish simultaneous progress, recovery of unfinished builds or
atomicity of [partial failures](https://www.mongodb.com/docs/v8.0/core/index-creation/#sharded-collections).

### Removing ready indexes

The [removal histories](mongo80/index_removal.py) install rank and
label indexes beside the identifier. Resolve the whole
[dropIndexes selection](https://www.mongodb.com/docs/v8.0/reference/command/dropIndexes/#command-fields)
before changing the ready catalog. Check a single name, an
unambiguous key pattern, one or two names in an array and the scalar
`"*"`. Retain the identifier in every case. Require a failure and an
unchanged catalog for the identifier and for an array containing an
[absent name](https://www.mongodb.com/docs/v8.0/reference/command/dropIndexes/#index-names).
The [rollback test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/rollback_index_drop.js#L19-L33)
requires `IndexNotFound` (27) and preservation of the original catalog
when the other name exists. For `["*", "missing"]` and the reverse
order, neither name exists. Score the name-list requirement on the
reply and each subsequent catalog. Independently check atomicity.
If the request fails with code 27, require the entire original
catalog. A successful reply must have exactly the scalar wildcard
effect on every endpoint. Keep a contrary success visible even if
the catalogs agree. Partial deletion fails both interpretations.

Check standalone storage and two populated owners with an ascending
identifier shard key. Inspect both physical catalogs, a router list,
an index consistency check and all rows. Flush and reopen the owners
after one removal by key. Use the C client's named and wildcard drops
and consume the index cursor after each. Concurrent builds, duplicate
selections and changes involving conflicting definitions need separate rules.

### Removing a partially installed index

If only some shards build an index, the manual describes
[removal through the router](https://www.mongodb.com/docs/v8.0/core/index-creation/#sharded-collections).
The [cleanup histories](mongo80/index_cleanup.py) start from the resulting
catalog state. Both owners hold chunks, the identifier and an unrelated
label index. One owner has an additional ordinary or expiry index. Verify
both lists and require the missing shard in the sole `InconsistentIndex`
finding. Send a single name or unambiguous key pattern to `dropIndexes`
through the router. Require success from the owner that held the index.
Then check both physical catalogs,
the router listing and an empty consistency report. Check placement,
the original UUID and all rows. Repeat with the other owner missing
the definition. The persistent cases reopen both members before and
after the removal.

The cleanup instructions leave the aggregate status unspecified.
The [routed index tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/index_and_collection_option_propagation.js#L120-L177)
discuss suppression of errors and aggregation when no shard succeeds.
The [concurrency suite](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/concurrency/fsm_workloads/collMod_options_with_index_ops.js#L39-L49)
also permits IndexNotFound on drop. In this model success requires
only the installed owner's successful raw result. For an aggregate
IndexNotFound (27) require both raw results, including 27 on the known
missing peer. Check overall success independently. After cleanup,
repeat the selector and require 27 from both owners and the router.
An invalid drop response still fails the history. Its four diagnostic
reads earn no credit.

Direct setup gives a known partial catalog without introducing a race.
These cases leave the original cause of a partial build, concurrent
operations, array selection and multiple differing definitions open.

### Shard key refinement

The [refinement model](mongo80/refinement.py) checks prefixes as ordered
sequences of field and type pairs. Require a supporting index before
appending a suffix. Reject a reversed key, an absent index or a lone
sparse or partial candidate. On success keep the same records and
ownership. Verify the resulting ranged key by attempting to drop or
hide its sole visible supporting index. The old shorter index no
longer protects the refined collection. A longer index with the new key
as its prefix can also provide support. On routed builds check a single
member response under `raw`. Require the local member address and a
nonempty shard label. Check any reported counts against the catalog.
The C command monitor verifies key field order independently of the
later catalog enumeration.

The [hashed exception](https://www.mongodb.com/docs/v8.0/tutorial/drop-a-hashed-shard-key-index/)
applies to a separate collection with a supporting ascending index.
Stop balancing and require zero orphans. Drop the hashed index by
its specification, resume balancing and verify another insert.
Tests do not cover rebalancing after a topology change. Changes of an
existing field's type, unique shard key refinement and concurrent
index builds remain outside this model.

### Unrestricted BSON options

For manual options of type any or BSON type there is no single
invalid BSON type to reject. Count the literal types separately
for each option on accepted command envelopes and clean exits.
The [additional histories](mongo80/bson_option_values.py) expand
18 fields that previously had only one type. The combined
inventory covers at least two types for each of the 56 fields.
This is a property of the planned inputs. The audit records how
many different types have passing observations. Types can occur
in different histories and do not establish that a comment was
logged, inherited by a cursor or returned to a user.

Check stored settings with an embedded document and a mixed array.
Verify the complete nested value on creation and in the query
settings inventory. For the plan cache, check that clearing plans
leaves an index filter present and that clearing the filter removes
it. Observe both capped destinations, inline reduction, public
metadata, configuration commitment, connection removal, backup
lock depth and command events. The binary comment on an empty
user listing is a public command argument. It cannot request
credentials. For the held insert, live index build and clean
shutdown, use the existing private schedules with new comments.

### Dynamic option values

The [two placeholder names](mongo80/dynamic_option_pairs.py)
describe BSON structure. Both sides of each pair supply the manual
type. Neither earns a type rejection. The ordinary single-field
comparison excludes dynamic keys. These two value comparisons also
require the exact registered requests, predicates and rules.

* For `getParameter` the string is a field name. Compare a known
  name with an unknown name using the same integer marker. The
  latter must fail with InvalidOptions and the missing-option
  message from the pinned release test. Require the same value
  when reading the known name with a different marker.
* For `currentOp` the query fields together describe the document.
  Filter an unused namespace by equality and by a singleton
  membership list. Both result lists must be empty. A scalar
  operand in the membership test must fail without an operation list.

Repeat each request using the simple C database command. Check
the monitored fields and the client and server codes on failure.

### Log and certificate rotation options

The [rotation cases](mongo80/rotation_option_pairs.py) use the
wire protocol and observe the same private deployment throughout.
For the server log, the command page specifies a string comment.
The generic comment declaration accepts arbitrary BSON. Keep the
command-specific requirement explicit. A documented string must
reach the diagnostic log after the private file is reopened. A
binary value must produce a command error under this interpretation.
Check that the active file retains its identity and existing bytes
and that the archive is unchanged. These tests enable logging for
all commands. Ordinary logging has a separate observation.

For certificate rotation send a binary message before installing
any replacement. Require a command error and the original peer on
the held connection and on a fresh handshake. Install the test
replacement for the valid string command. Check the new log message,
the old leaf on the held socket and the new leaf on a fresh socket.
The two allowed success encodings both exclude write errors. Only
that exact status predicate can serve as this control.

### Account option types

The [three account cases](mongo80/account_option_pairs.py) use
isolated loopback standalones and no login attempts. Require a
command error with a positive code, a message and no user list for
one fixed binary value in place of a string password or a Boolean
projection switch. Only the complete registered requests, predicates
and sequence may use the binary marker. No literal password is a
permitted input. Valid passwords exist only at the adapter boundary.

After a failed create, check the empty listing. After a failed
update, check public metadata including the same account UUID.
Follow each with the typed command and verify the resulting public
metadata. Command monitoring must redact the entire body of both
accepted and rejected create and update requests. The separate
projection case uses an empty database with no account creation,
a local selector and an explicit false control. It never requests
credential output for a user.

### Sampling and compaction options

The [catalog options](mongo80/sampling_option_pairs.py) check a
single binary value in place of each of three declared types.
Use both direct requests and the monitored C database command.

On an isolated primary and through a router, enable sampling at
0.5 requests per second. Reject the binary mode, binary rate,
unknown mode, zero and 50.5. A change to five must still report
the initial rate as the old configuration. Check the upper bound
of 50 followed by a change to off. This measures configuration
state. The number of queries sampled is outside these checks.

On an empty encrypted catalog, bind the collection and queue
UUIDs separately. Reject a binary value in place of the complete
token document. Require the original identities, unchanged
schema and empty state collections before the valid command.
The valid request uses the existing inert binary
fixture. Check all six zero counters and require no temporary
queue. No account, key service or encrypted records are required.

### Live operation controls

The [operation cases](mongo80/operation_option_pairs.py) tie each
request to a private process, operation or index group. Preserve
the worker's original start point across the additional commands.

* On an isolated elected member reject an unforced stepdown with
  no eligible successor. Reject a binary force or catch-up time in
  separate histories and check that the primary remains writable.
  Require a successful forced stepdown, ping, hello and secondary
  state on the same member. Release the isolated secondary with
  a zero freeze before teardown. Repeat through the direct C client.
  A premature transition cannot change the subsequent requests.
  Check the original primary expectation and the typed stepdown
  independently, then keep the secondary and release checks. After
  the history, wait for the private member to become writable again
  before sending the process termination signal. This readiness
  barrier uses the bootstrap hello and earns no coverage credit.
* Block only the history's tagged insert. Read its operation id
  from the scoped observation. After rejecting a binary id, observe
  the same blocked write before cancelling that specific operation.
  Require interruption, release the lock and check the stored data.
* Keep a two-index build open on a private three-voter primary.
  Reject an invalid name list, invalid quorum and a subset of the
  group. After each rejection the new index cannot serve a hint.
  Change quorum for the whole group. Inspect both the successful
  build and the independent unique-key conflict history.
* Run shutdown only on the designated disposable server. A ping
  must still succeed after rejection of each malformed option.
  The positive observation requires a closed connection followed
  by exit status zero. No ordinary success reply substitutes for it.

### Administrative option controls

The [administrative cases](mongo80/admin_option_pairs.py) check
fourteen manual paths in eight commands. Require a positive command
code and a message for a single binary substitution. Repeat the
control through the C database command and compare the monitored
arguments. On a directly connected replica member this includes
the primary-preferred read preference. On a standalone it is absent.

* Look up a private note by its unique message before and after
  rejecting a malformed payload. After the accepted request require
  a single no-op entry with the original nested data and timestamps.
* Seed a 1.5 hour minimum retention period on the disposable replica.
  Check capacity and retention after each rejected resize, including
  989 MiB and negative hours. Check 1,024 MiB in bytes and scaled
  units after success, together with 2.5 hours of retention.
* After a majority write check the configuration with and without
  commitment status. Reject invalid configuration options without
  changing the version, host or tags. Use the bound version plus
  one for a non-forced tag change. Check another majority write,
  commitment, member status and application data. Use a separate
  replica for the force test. Both requests there have the same
  original version plus one and the same tags. Check the initial
  version after rejection and the increment after the valid change.
  Only these registered C batches may use a returned version for
  reconfiguration. No later result changes either request.
* Start with two explicit defaults. Preserve both update timestamps
  and both values across five rejections. Set majority defaults,
  read them back from storage and cache and check an ordinary write.
* Exercise the write barrier on its own replica. Reject malformed
  options and an unknown reason. Reject a conflicting reason while
  enabled, permit reads, then disable with the original reason and
  check another write. The authenticated writer cases separately
  test enforcement.
* Use private standalones for a single compaction pass and for
  dropping outgoing connections. The release sets a one MiB minimum
  for the compaction target. Check the retained data and indexes.
  Target only the loopback name in the connection list and verify
  the same server version after each attempt.

### Search option validation and forwarding

The [five request histories](mongo80/search_option_pairs.py) use
a private management service. Each starts with a fresh collection.
The server must discover its UUID, which the harness checks in each
service request and again at the end of the history. Repeat with
the C driver, checking one application event per command and
reconciling server errors with the C error.

The [release command types](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/search_index_commands.idl#L76-L163)
constrain nine options. Replace each with binary and require a
command failure **before any service request**.

| Command | Locally checked paths |
| --- | --- |
| `createSearchIndexes` | `indexes`, the sole model's `name`, `type` and `definition` |
| `updateSearchIndex` | `name`, `id`, `definition` |
| `dropSearchIndex` | `name`, `id` |

For update and drop exercise both selectors individually and
reject the pair together with code 72. For update reject omission
of both selectors with that code as well.

The definition itself is a document. Test eight inner paths on
creation and again on each form of update. Substitute binary at
`analyzer`, `searchAnalyzer`, `mappings`, `mappings.dynamic`,
`mappings.fields`, `analyzers`, `storedSource` and `synonyms`
individually. Require exact forwarding of the supplied document.
The peer sends a deliberate error with code 207, following the
[published propagation test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/with_mongot/search_mocked/text_search_index_commands.js#L349-L363).
The server must return that code with a message and no successful
creation receipt. For each control require the corresponding service
request, a successful command and the expected receipt on creation.

These sixteen command and field combinations are reported under
`forwardedPair`. The verdict covers forwarding and propagation only.
The scripted peer supplies the outcome, so the check cannot establish
the accepted types or error numbers of a hosted indexing service.

### Shard registration and catalog changes

The [catalog histories](mongo80/registration_option_pairs.py) pair
each valid change with a single binary type substitution and an
immediate check of the original state. Require a command failure
and a nonempty message. Check a positive code and the corresponding
C error code. For a malformed merge bounds array, use the same
[independent error checks](#zone-and-chunk-option-types) as for a
malformed split selector. Verify the C error mapping even if the
separate full error document check fails.

* Repeat [shard registration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/addshard_idempotent.js#L12-L37)
  with the exact name and address of the existing private replica
  set. Reject a binary name and the
  [reserved name](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/addshard2.js#L95-L103)
  `config`. Require both identical retries to succeed. Verify
  two entries in the registration list and the stored catalog,
  with the data shard timestamp later than the original config
  shard timestamp and both unchanged across all four requests.
  The exact C program receives the loopback address from the
  deployed fixture. Its monitoring predicate retains the symbolic
  replica set address. No reply determines a destination.
* Preserve the primary and stored rows of an existing database
  after a malformed or conflicting primary selection and after a
  repeated selection of the current primary.
* Begin with two zone names on one shard. Check both names after
  rejected removal, the remaining name after successful removal
  and the empty set after removing the other name.
* With indexes on both field orders, reject a reversed key
  prefix. Verify the ordered key and original UUID before and
  after successful refinement. For three explicit cuts, verify
  that a rejected merge with a misaligned endpoint leaves all
  four chunks intact. Only the inner cut disappears on success.

### Explicit collection recipients

The [recipient histories](mongo80/recipient_option_pairs.py) use
two private shards. Reject a binary recipient and an unregistered
name, preserving data and ownership after each request. The
[release declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/request_types/reshard_collection.idl#L159-L192)
make the destination mandatory for a move and optional for key
removal. The separate automatic key removal case covers omission.

1. For [moveCollection](https://www.mongodb.com/docs/v8.0/reference/command/moveCollection/)
   also reject omission. Then move only the selected collection.
   Verify that the database primary and the second collection
   stay in place. Write a new row and check the selected owner.
2. For [unshardCollection](https://www.mongodb.com/docs/v8.0/reference/command/unshardCollection/)
   distribute eleven records across three chunks with the middle
   chunk on the destination. Consolidate onto that shard. Require
   the sharded distribution entry to disappear and every record
   to be present. Build a unique label index omitting the old
   shard key. Accept a fresh label and reject a duplicate of one
   that arrived from the original primary.

Check each positive command by bracketing it with two router
clock reads on the same deployment. Require an interval of at
least 300,000 milliseconds on both paths. The time spent on the
earlier failures cannot count toward it. Repeat with monitored C
commands and a socket budget of 600 seconds. Direct residence
checks run only on the raw path. The fast suite omits these four
histories. The full run and the focused suite include them.

The [applier count checks](mongo80/applier_tasks.py) hold the namespace
and recipient fixed. Reject 64-bit counts zero and 257 with BadValue
and a string count with TypeMismatch. Check ownership or distribution
and the original documents after each failure. Only then start timing.
Use a 64-bit count of one for the concurrent move and an int32 count
of 256 for the explicit single-shard key removal. Verify the resulting
placement, including the writes concurrent with the move. The count
does not imply a particular level of parallelism.

### Chunk and range transfer options

The [transfer model](mongo80/move_option_pairs.py) stops the balancer
and inserts eleven records before cutting the key space at zero and
twenty. The database primary owns all three chunks. Freeze four
transfers to a second, initially empty shard.

* Use [moveChunk](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
  with the point zero or the exact bounds of the middle chunk.
* Use [moveRange](https://www.mongodb.com/docs/v8.0/reference/command/moveRange/)
  for the same interval or for 1 inclusive to 11 exclusive. The
  second choice leaves five intervals, four on the original shard.

For each control replace one field at a time with generic binary.
Require rejection with an error code and message for all thirteen
manual paths, plus the range deletion flag from the release declaration.
Repeat with null and a string for the optional Boolean fields from
the [published IDL tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/idl_test.cpp#L5363-L5410).
Repeat with the recipient alone changed to an unknown shard name.
After each error compare the full partition, sorted by lower endpoint,
and the records held by each member.

Use throttling, one acknowledgment and blocking deletion for the
positive command. Check both sides of each boundary. Insert one
new key in the transferred interval and another above it. Require
exactly one physical copy on the correct shard, a sorted merged
read through the router and the original database primary. The C
driver uses the router only. It checks all command events, the
catalog by UUID and the routed results. Direct member reads belong
to the raw protocol checks.

### Zone and chunk option types

The [interval controls](mongo80/range_option_pairs.py) cover eleven
paths on a router with one config shard. For each one, substitute
generic binary at exactly one option. Require rejection with a
message and check the corresponding valid request on the same
fixture. Repeat through the simple C command with monitored
arguments. Require the positive server code in the reply and C error
except for the separate split envelope checks below.

* Check the initial shard membership and the association with
  `East`. Bind the interval from zero inclusive to ten exclusive.
  The [published zone checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/update_zone_key_range.js#L18-L83)
  require code 178 for a containing interval and 9 for a reversed
  interval. Change each endpoint independently as well. Inspect the
  exact namespace, tag and endpoints after each error. The matching
  null assignment must remove the range before removing the shard
  from the zone.
* With the balancer stopped, bind the source UUID and inspect the
  [chunk intervals](https://www.mongodb.com/docs/v8.0/reference/config-database/#mongodb-data-config.chunks).
  Require complete coverage, one owner and no jumbo marks. On a
  single interval, clearing an unmarked chunk and requesting a
  bounded merge must leave that interval intact.
* Check the [three split selectors](https://www.mongodb.com/docs/v8.0/reference/command/split/)
  separately. An explicit point cuts at 4. A point lookup at
  −5 selects a five-record range with median 1. For full bounds
  on a hashed key, compute the median from the five fixed key
  vectors. Require exactly two adjacent chunks with that boundary.
  Merge them and require the original interval and all records.

For a malformed split, check the release
[ErrorReply](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/basic_types.idl#L436-L453)
fields separately on both paths, including a positive error code
and a nonempty code name. Independently check the C driver's
[error mapping](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-rpc.c#L130-L151).
Absent or zero codes give 17 (query failure). A server code of 17
maps to 59 (command not found). Other positive codes pass through.
The C command list is serialized before the first reply. Its catalog
read joins the namespace to chunks by UUID on the server and checks
that UUID against the one initially returned. Raw commands can use
the previously bound UUID as a query argument.

### Router option types

The [router controls](mongo80/route_option_pairs.py) use a private
config shard. Send a generic binary value at each of 26 constrained
paths individually. Require command failure with a positive code and
message. A valid control in the same history keeps every other field
unchanged. On a separate fixture require the corresponding simple C
command, database, event, returned reply and matching server error.

* On a populated collection with a unique supporting index,
  [sharding](https://www.mongodb.com/docs/v8.0/reference/command/shardCollection/)
  must preserve the UUID. Check the unsharded catalog and indexes
  after each rejection. For a new time series the rejected attempts
  must leave no public collection. Reject the unknown granularity
  `weeks`. With `hours`, verify both indexes and two measurements.
* Request [the existing shard key](https://www.mongodb.com/docs/v8.0/reference/command/reshardCollection/)
  with `forceRedistribution` false. The [published retry](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/reshard_collection_retryability_with_uuid.js#L166-L185)
  preserves the UUID. Check the UUID and key after all seven
  rejections and the successful command. Verify index definitions,
  ownership and data in the final state.
* [Consistency checks](https://www.mongodb.com/docs/v8.0/reference/command/checkMetadataConsistency/)
  select a clean sharded namespace. The [8.0.38 lock-time constraint](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/metadata_consistency_types.idl#L465-L474)
  allows zero through 2,147,483,647 milliseconds. Require rejection
  immediately outside both ends. Require an empty closed cursor at
  the inclusive maximum and at ten seconds.
* After malformed balancing requests the catalog must still show
  128 MiB with balancing and automatic merging enabled. Check 256 MiB
  with both disabled, then 512 MiB with both enabled. Keep the
  independent integer type requirement on the raw and C replies.
  Toggle migration permission separately and check the stored flag.
* In the cluster-wide case require a rejected time limit to preserve
  the current mode. Successful stop and start requests must switch
  the mode and preserve monotonic round counters.

### Redistribution and key removal

The [redistribution model](mongo80/redistribution.py) runs on private
deployments with a single donor that is also the recipient. Stop the
balancer. For automatic completion on a different key, bracket the
command with UTC date observations on the same router. The elapsed
interval must span at least the documented
[five minutes](https://www.mongodb.com/docs/v8.0/core/sharding-reshard-a-collection/#minimum-duration-of-a-resharding-operation).
The transport budget is an adapter bound and contributes no success
evidence. A completed operation preserves prior indexes, adds support
for the new key and permits dropping the old single-field index.

The three concurrent resharding cases are fixed before dispatch. Send the
initiating operation on its own connection before the
[monitoring pipeline](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/steps-reshard-a-collection.yaml#L45-L96).
Poll only on an empty, exhausted cursor. Check the namespace, shard,
key and timing metadata on every returned operation. Once visible,
insert a document and request early commit or cancellation. Check the
initiator's outstanding reply. Cancellation must preserve the old
index and key, including on a forced same-key redistribution. Both
decisions preserve the concurrent insert.

The [replacement histories](mongo80/resharding_fields.py) separately
exercise source identity, distribution, zones and replay of a
resharding UUID. Two use an explicit interval with separate
namespaces and operation identifiers. Both observe the current
operation and perform a concurrent write. One requests early commit
immediately. The other follows the [release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/resharding_commit.js#L30-L42)
and first waits for the [coordinator's clone timestamp](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/libs/resharding_test_fixture.js#L1295-L1306).
Match exactly one projected row for this namespace with a positive
[BSON timestamp](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/s/resharding/coordinator_document.idl#L87-L104).
Only an empty closed cursor on the same catalog permits a retry.
This is a release-specific synchronization point. Concurrent inserts,
the new key, both retries and replacement identity stay observable.

The [commit command](https://www.mongodb.com/docs/v8.0/reference/command/commitReshardCollection/)
and the original request each require success. In a registered
replacement, paired decision or option schedule a decoded error
339 (`NoSuchReshardCollection`) fails the commit or abort. The
runner still reads the already dispatched
replacement on its original socket. Only if that reply passes can
the runner check the remaining catalog and document assertions.
No second request substitutes for either result. Missing replies
and all other decision failures stop the history. No history gets
credit for an unsuccessful decision, including when the subsequent
checks on the initial request and the collection all pass.

#### Resharding decision timing

For commit, abort and cancellation of forced redistribution on
the original key, run [paired schedules](mongo80/redistribution.py).
Both observe the live command with `$currentOp` and insert an
application record before sending the decision. One sends it
immediately. The other follows the release's [clone timestamp
wait](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/libs/resharding_test_fixture.js#L1295-L1306)
for the namespace on the coordinator. A populated row must have
a positive BSON timestamp. This wait is separate from observing
the running operation. Require decision success in both cases.

In the second schedule require the [published cancellation code](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/resharding_abort_command.js#L176-L189)
341 on the original request after an abort. No post-decision
race is requested. Confirm preservation of the concurrent row,
the old index protection and the later write. On commit, require
success on the original socket and the new key's support index.

On a collection with a French default, check the locale and
strength in the catalog before and after resharding. Reject
[an explicitly non-simple key collation](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/reshard_collection_basic.js#L62-L69)
with code 2. Separately require rejection of omitted collation
and preservation of the old catalog as specified by
[`reshardCollection`](https://www.mongodb.com/docs/v8.0/reference/command/reshardCollection/).
Check that any success preserves all old indexes and adds support
for the new key. Verify ownership and all rows on either path.

Unsharding requires a sharded namespace. The
[command definition](https://www.mongodb.com/docs/v8.0/reference/command/unshardCollection/)
requires removing active zone associations first. Its considerations
also mention automatic zone removal. With a range still referencing
the zone, apply the specific prerequisite. Reject
[resharding without replacement zones](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/reshard_collection_basic.js#L106-L121)
with code 2, then reject unsharding. Verify that the original
association still prevents removal of the last member. Remove
the range first, then the membership.

Bracket the successful explicit-recipient command with two
dates from the same router and require a minimum interval of five
minutes. The clock bound applies only to ordinary completion.
Verify absence from the distribution stage and eligibility for a
unique secondary key unrelated to the old key. The driver case omits
the recipient and runs on the sole available shard. Use the explicit
recipient in the wire case.

For [cancellation](https://www.mongodb.com/docs/v8.0/tutorial/stop-unsharding-collection/),
dispatch a separate unshard request. Observe its active command on
the router through `$currentOp` with `localOps: true`. Require one
identified request with a positive elapsed second count. This filter
narrows the cancellation window and does not establish an admission
latency bound. Reject cancellation on the application database. Write
to the collection, then stop key removal on admin and collect the
initiator's failure. Check the original index, its protection, shard
distribution and all five documents. Move commands have rejection
examples only. Actual movement between owners, metadata cleanup after a primary
failure and multi-shard synchronization require other profiles.

### Router administration

The [administration histories](mongo80/routing_admin.py) use a fresh
one-shard deployment per case. Address the member directly for the
deprecated [orphan cleanup wait](https://www.mongodb.com/docs/v8.0/reference/command/cleanupOrphaned/).
No range contains orphans. Check the full namespace and the deprecated
starting key, then check distribution and every owned record. A
populated unsharded collection also admits a direct wait on admin.
Require rejection on the router and outside admin. Keep privileged
access as a prerequisite when authorization is enabled. This profile
does not exercise privileged cleanup with authentication. For
[cache invalidation](https://www.mongodb.com/docs/v8.0/reference/command/flushRouterConfig/),
exercise collection, database and global scopes separately on each
endpoint. Route the next insert and read through the router. This
observes reachability and data after a refresh. Stale routing during a
concurrent remote migration remains open.

An address-bearing registration request can refer only to the private
member and is sent outside admin. The other request has a deliberate
type mismatch. No request can configure a peer supplied by a caller.
Reject an unknown shard removal. With no alternative recipient a
[transition to a dedicated config server](https://www.mongodb.com/docs/v8.0/reference/command/transitionToDedicatedConfigServer/)
cannot complete. The manual describes drain states without mandating
the exact time of rejection. Admit either a failure or a nonterminal
drain reply. Check that the original member remains and serves all
application records.

The range and chunk rejection cases exercise missing or conflicting
selectors, unknown destinations and database scope. The manual labels
[`moveChunk`](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
as internal. Successful movement requires a second shard. After
rejection, merge at the original outer bounds and split at the old
interior point. Check ownership, absence of orphans and every record
on both sides of the boundary. This does not establish that every
unobserved chunk version stayed fixed.

The [routing option histories](mongo80/router_options.py) repeat the
missing recipient cases with each documented spelling of the throttle
flag, with and without a jumbo override. Enable deletion waiting for
one chunk attempt and specify a write concern on each throttled
attempt. For a recipient that already owns the selected chunk, the
release rule for disabled throttling requires a successful no-op
even with an unsatisfiable migration concern. Check the manual's
rejection prediction independently. The distinct-recipient controls
above exercise the actual transfer.

For [partial reads](https://www.mongodb.com/docs/v8.0/reference/command/find/),
hold all shards available. Run the same sorted query with
`allowPartialResults` absent, false and true. Both the first batch
and the continuation must contain their full expected rows. Neither
cursor document may indicate a partial result. Under the C driver,
require omission by default, exact forwarding of explicit flags on
find, and omission on getMore. [Separate wire histories](#cursor-batches-during-shard-loss)
cover member loss. [Client checks](#c-driver-iteration-with-a-missing-owner)
cover iteration with the second owner down before the find.

## Three voting members

The [three-voter model](mongo80/voters.py) uses three distinct
localhost endpoints with the same set name and data-bearing members
of equal priority. [Initiate](https://www.mongodb.com/docs/v8.0/reference/command/replSetInitiate/)
once. Select any initial permutation with exactly one writable primary
and two secondaries. Bind the endpoints to the initial roles for the
rest of the history. Require matching membership, self address, primary
address and role in [hello](https://www.mongodb.com/docs/v8.0/reference/command/hello/).
Check each member's own status directly so an old peer heartbeat
cannot stand in for a current observation.

After an insert acknowledged by all three, observe each follower
using secondary read preference. During application lag, accept only
the modeled earlier rows in identity order. A secondary write must fail
and leave all rows intact. For the C client, supply three seeds,
`replicaSet=specRS` and `directConnection=false`. Require
[discovery](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring.md#L296-L313)
through the public driver, the insert and update command sequences
and the updated result of a default read.

### Negotiating hello

For an unversioned [legacy handshake](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/handshake.md#L51-L63),
send `isMaster` or `ismaster` on a fresh connection. Require no
`helloOk` in the response if the request omitted the field. Send it
again with `helloOk: true` and require the [same flag in the reply](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/mongos_helloOk_protocol.js#L12-L21).
Switch to `hello` on the same connection. On standalone and router
require the connection ID and wire maximum to stay fixed, and the
writable role field to change from `ismaster` to `isWritablePrimary`.

The separate [member discovery program](mongo80/member_discovery.py)
uses a passive follower, hidden delayed follower and arbiter alongside
the primary. On the passive follower a rejected insert returns
NotWritablePrimary (10107). A find without secondary permission
returns NotPrimaryNoSecondaryOk (13435). The
[reported wording](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/not_primary_errors_returned_if_client_sends_helloOk.js#L20-L71)
must contain “not master” before negotiation and “not primary”
afterward. Exclude the other wording on each check. Interleave
two fresh connections between two post-negotiation pairs. Only
the original one has negotiated. Read back the initial contents
from the primary and the explicitly selected secondary.

### Maintenance on a secondary

On a private three-member set, let `q = 0` be the number of outstanding
[maintenance tasks](https://www.mongodb.com/docs/v8.0/reference/command/replSetMaintenance/)
on one secondary. Verify both followers can read the initial document.
Reject a request outside the admin database without changing availability.
On admin, each successful true request adds one task. Each successful
false request with `q > 0` removes one, even on a fresh connection.
Exercise depths `0 → 1 → 2 → 1 → 0`. Each mutation runs exactly once.

For positive depth require local [state](https://www.mongodb.com/docs/v8.0/reference/replica-states/)
3, the label `RECOVERING` and failure of the original secondary read
without a cursor. At zero require state 2 and `SECONDARY`. Only while
crossing zero may a status read observe the complete previous local
state during convergence. The task count is private to the model.
An insert at depth two must still achieve `w: 3` within the declared
budget. Check it on the other follower and after release on the served
member. This checks synchronization and restored access separately.
Removing a task at zero, interruption and concurrent elections remain open.

### Requesting the primary as a sync source

Use default chaining and index build settings with three healthy
data members after both followers can read a common prefix. Resolve
roles once to both the configured addresses and their numeric member IDs.
[Source selection](https://www.mongodb.com/docs/v8.0/reference/command/replSetSyncFrom/)
outside admin or naming the requesting secondary itself must fail.
Confirm the data remains readable. Request the current primary once.
Allow the already selected primary as a valid case. Require its
address as `syncFromRequested`, no lag warning and, if supplied, a
`prevSyncTarget` from the other configured members.

Derive the [rejection codes](https://www.mongodb.com/docs/v8.0/reference/error-codes/)
from the [published topology tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/topology_coordinator_v1_test.cpp#L1620-L1804).
Require both code and name. If a rejected request echoes the target
it must identify that host. The topology test asserts that its local
builder contains the address for a primary rejection. An
[OP_MSG error](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/rpc/reply_builder_test.cpp#L159-L183)
has a status and any explicitly supplied extra fields. The internal
test does not specify that the command passes its builder to that
error path. Score the stronger echo-presence claim for the primary
separately, retaining a failure when only the status is returned.

| Requester | Requested source | Code | Name |
| --- | --- | --- | --- |
| Primary or arbiter | Other data member | 95 | NotSecondary |
| Secondary | Host outside the configuration | 74 | NodeNotFound |
| Secondary | Self or arbiter | 72 | InvalidOptions |
| Index-building secondary | Member without index builds | 72 | InvalidOptions |
| Voting secondary | [New nonvoter](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/topology_coordinator_v1_test.cpp#L2007-L2026) after initial sync | 72 | InvalidOptions |

In [status](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetStatus/)
require the source address and ID in both the outer document and the
local member row. The primary always reports the empty string and
`-1`. While the follower selects a source, allow the other follower
or an empty source transiently. Require the primary as the final source
before and after a replicated write. Both status reads have the
same 30-second convergence bound because
[fetching an oplog batch triggers source evaluation](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.maxNumSyncSourceChangesPerHour).
Reject contradictory address and ID pairs immediately. Follow the
[replication tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/rslib.js#L42-L65)
by waiting for the requested peer with a
[status poll](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/libs/sync_source.js#L70-L79).
Never retry the write or the selection request. The override is temporary. A
different upstream follower, disabled chaining, initial synchronization
and expiry after disconnection, lag or restart are separate obligations.

The 30 second deadline bounds the test. It supplies no server guarantee.
If the last complete observation at the deadline matches the allowed
interim state, record the duration, poll count and which state remains
(another secondary or no source). The first deadline stops the history.
After the second deadline, verify the original primary on its own
connection. Never credit a timed out step, repeat a mutation or continue
from a socket timeout, an inconsistent status or an invalid frame.

### Secondary-to-secondary replication

Run the [chaining histories](mongo80/sync_chaining.py) on separate fresh sets.
The disabled and override histories have a common prefix.
Bind the three original member identities after the election. Require
default chaining, a committed configuration and the default false
override on every process. Ask the second follower to follow the
primary. Pause the first follower's producer, write a marker with
two acknowledgments and compare the prefixes on both followers.
The [published sync helper](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/rslib.js#L42-L65)
uses this ordering to select a source that has newer data. Issue
`replSetSyncFrom` once to the paused follower naming its peer. Resume
the producer and check both copies of the sync source address and ID
before verifying the new prefix on the receiver.

[Disable chaining](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/disabling_chaining_changes_sync_source.js#L22-L38)
on the same three members at the next configuration version. Write
with three acknowledgments. Require a committed configuration, the
new version on every member and both followers sourcing from the
primary. Both configuration histories require these steps.

In `voter_chaining_disabled`, keep the primary reachable with both
followers caught up and request the other secondary again. The [command manual](https://www.mongodb.com/docs/v8.0/reference/command/replSetSyncFrom/#behavior)
permits success while leaving the target unchanged. Check that
distinction after one more replicated write. The [partitioned test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/no_chaining.js#L55-L66)
disconnects a member and has a different reachability condition.

Keep the first status check strict. If both source fields on the
receiver agree with the top-level fields and indicate the requested
secondary or no source, retain the failure and complete five more
checks. Require the same configuration and a false local override.
Replicate another write, verify the resulting prefix and wait up to
30 seconds for the follower to use the primary. Issue no second source
request. The [release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/disabling_chaining_changes_sync_source.js#L35-L38)
uses another write to trigger reevaluation. This later observation
cannot establish what happened immediately after the request.
A malformed or inconsistent first reply stops the schedule.

Two more [disabled histories](mongo80/sync_chaining.py) hold the
primary reachable and pause the right follower's producer. In each
case both followers initially have three markers. Request the left
follower once. Place marker four either before or after that request.
Use two acknowledgments and prove the left follower has marker four
while the requester still has three, then release the producer. This
ordering changes which member is ahead at the instant of the request
without changing either the requester or its configuration. The
first status after the right follower catches up must identify the
primary. Keep a coherent different source as a failed sample. Check
the same configuration and override, replicate a fifth marker and
separately require convergence. No retry replaces the initial sample.

The [partitioned source test](mongo80/partition_source.py) uses the
[release's disconnected pair](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/replsets/no_chaining.js)
on three private voters. Only member 0 is electable. Keep chaining
disabled and verify that the local override is off on every member.

1. Start with a row on every member and the primary as source on
   both secondaries. Break only the link between members 0 and 2 in
   both directions. Both endpoints must report the peer down and
   member 1 healthy.
2. Write another row and verify it on member 1. Require member 2 to
   retain its original prefix at six observations over at least ten
   seconds. Recheck the broken link.
3. [Pause the receiver](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/replsets/rslib.js#L42-L65),
   write a third row and verify it on member 1. Confirm member 2
   still has only the first row. Ask it once to follow member 1.
4. Restart the producer and wait ten seconds. Score **one** read,
   with no outcome-dependent retries. The release test predicts
   three rows. The [documented no-op](https://www.mongodb.com/docs/v8.0/reference/command/replSetSyncFrom/#behavior)
   predicts only the first. An intermediate prefix satisfies neither.
   The elapsed intervals are test parameters.
5. Reconfirm both directions, reconnect, verify health and write a
   fourth row with three acknowledgments. Check the complete prefix
   and convergence on the primary at both followers.

Two fixed loopback listeners relay only to their own corresponding
child processes. The initial test greeting identifies a member and
cannot select an upstream host. Application commands go directly to
the private processes. Record only the sample count, elapsed times
and two refusal counts. Both counts must be positive. The report
checker rejects incomplete or shortened windows.

A fresh set checks
[automatic chaining with the local override](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/replsets/cluster_chaining_override.js).
Enable it only on member 2 before the partition. Check all three
local values and the periodic noop setting. No explicit source request
is allowed. Member 2 must identify member 1 by address and ID as its
source before the next insert. The insert must receive **three**
acknowledgments with the link still down. Check both secondaries for
the new row, the source on member 2, and both endpoints for continued
isolation. In both histories the replica configuration must still
disable chaining before restoration. On this second set reset the
override after reconnecting, verify all three values and check a
fresh write on both followers. Each set needs its own refusal counts.
Only the forced case has the two timed waits.

In `voter_secondary_chaining`, advance all three members without
issuing the disabled request. Set [enableOverrideClusterChainingSetting](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/repl_server_parameters.idl#L475-L484)
at runtime on the second follower. Read the parameter on all three
members and recheck the committed configuration. Prove the reverse
transfer with a second controlled pause, another selection and
readback. Require a final write acknowledged by all three, verify
the six records on each member and restore the override. The
[local override test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/cluster_chaining_override.js#L7-L33)
also exercises a partition. This history covers a healthy network.

In `voter_lag_warning`, stop only the donor's replication producer
after all three members have the first document. Bind its applied
timestamp T. Wait twelve seconds, then write a second document with
two acknowledgments. Check both prefixes. In the requesting secondary's
[status](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetStatus/),
require the primary as source, the donor's reported optime equal to T
and the requesting member's applied timestamp S to satisfy
`seconds(S) - seconds(T) >= 11`. Use the unsigned high 32 bits.
Neither a large increment nor elapsed wall time establishes this condition.

Submit one request naming the lagging secondary. The
[published warning](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/topology_coordinator_v1_test.cpp#L1840-L1879)
must identify the requested host and the ten-second threshold.
Require command success, the same requested host and the
[previous target](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/topology_coordinator_v1_test.cpp#L2028-L2080)
equal to the primary. Release the donor and verify it catches up.
Require a subsequent three-acknowledgment write to be visible on both
followers. This procedure checks the reply and later replication.
It leaves the lifetime of the temporary selection and log output open.

### Controlled primary change

First verify a common prefix on all members. [Freeze](https://www.mongodb.com/docs/v8.0/reference/command/replSetFreeze/)
the first secondary for 180 seconds and ask the primary to
[step down](https://www.mongodb.com/docs/v8.0/reference/command/replSetStepDown/)
without force for 120 seconds. The other secondary is the sole
eligible candidate. Require all members to report the new primary and
their new roles before either exclusion expires. Release the freeze
with zero. Insert on the new primary, then check both the prefix and
the new row on every member. Test rejection of an abort separately on
a stable set where no primary catch-up is taking place.

### Aborting primary catch-up

The separate [election history](mongo80/primary_catchup.py) requires
three fresh MongoDB voters. Use the
[published lag fixture](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/rslib.js#L694-L739)
to arrange three distinct prefixes. Confirm the seed on every member.
Suspend replication on the right, write with two acknowledgements,
then verify the left has this write and the right has only the seed.
Suspend replication on the left. Insert three primary-only rows and
confirm the left still lacks them. Every pause requires evidence that
the replication producer entered the selected failpoint.

Elect the left member. Require primary state, an active catch-up count
and a nonwritable greeting. Send
[replSetAbortPrimaryCatchUp](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/catchup.js#L226-L256)
on that member. Check all seven
[conclusion counters](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/libs/election_metrics.js#L65-L88)
against their pre-election values. Only the explicit abort counter
may increase and it must increase once. Require a writable greeting,
confirm the primary-only suffix is absent and release both producers.
After a new write with three acknowledgements verify identical records
and the expected role on all three members.

The exported history includes prerequisite actions. They carry no
public command credit. The harness rejects any changed prerequisite,
deployment target or schedule before sending a control.

### Failure and rejoin

Request [journal acknowledgment](https://www.mongodb.com/docs/v8.0/reference/write-concern/)
from all three and observe row 1 on each secondary. Stop one secondary
without changing the configured membership. The two survivors can
acknowledge row 2 by majority. For row 3, request three acknowledgments
with a 500 ms timeout. The insert succeeds with a write concern error
and the supplied concern. Require row 3 on both survivors.

Reopen the stopped process with the original address, data directory
and membership. Allow a nonwritable transition before secondary status.
Require ordered prefixes starting at row 1 while the secondary
[catches up](https://www.mongodb.com/docs/v8.0/core/replica-set-sync/).
After it shows all three rows, require an all-member acknowledgment
for row 4 and read the complete sequence from all three. Deadlines
bound the experiments. Election latency, primary loss during a write,
rollback, arbiters and network partitions remain open.

## Single-member replica set

The [replica profile](mongo80/replica.py) starts with an unconfigured
local process. The harness supplies its loopback port in the symbolic
address `member`. Use [one member with a local hostname](https://www.mongodb.com/docs/v8.0/reference/replica-configuration/)
and ID zero. After [initiation](https://www.mongodb.com/docs/v8.0/reference/command/replSetInitiate/),
repeat hello only for a successful but nonwritable observation. A
malformed reply fails immediately. A 30-second harness limit bounds the
wait and makes no assertion about election latency. Require a writable
primary with the declared set, host list and session timeout before
checking the configuration and [PRIMARY state](https://www.mongodb.com/docs/v8.0/reference/replica-states/).
Only the complete setup permits further histories in this profile.

### Replica configuration and primary state

The [topology model](mongo80/topology.py) binds the initial positive
configuration version for this deployment. A tag change preserves the
member address, id, vote and priority and requests the next integer
revision. Verify it through the configuration, member status and hello.
On `replSetGetConfig` replies require `config.version` to be BSON
int32 in the range 1 through 2,147,483,647. The [release config field](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/repl_set_config.idl#L143-L155)
has that range. Its [serialization rule](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/repl_set_config.idl#L46-L55)
uses the narrow integer whenever the value fits. Apply this check
before binding a revision for a subsequent request. Input coercion
and the representations on `hello` and `replSetGetStatus` have
separate contracts.

For the [commitment flag](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetConfig/#output)
distinguish readiness for writes from commitment. Require a boolean
when first requested. After a successful majority write on the sole
member under a known revision, require true. Repeat this write under
each newly installed revision before asserting commitment. A rejected
change preserves the last revision and sole member's identity.

Check the [one-voter counts and operation times](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetStatus/).
With no secondary, the primary has no upstream. The majority read point
cannot exceed the last committed operation timestamp. Reject an attempt
to sync from self, a maintenance toggle on the primary and an unforced
step-down without an electable replacement. Check writability and member
state after each refusal. The [three-member profile](#three-voting-members)
exercises a successful handoff.

### Forced stepdown on a single member

Give each [schedule](mongo80/forced_stepdown.py) one fresh voting
member. Seed a collection using majority writes and retain the same
client connection. A positive [freeze](https://www.mongodb.com/docs/v8.0/reference/command/replSetFreeze/)
on the primary must fail with NotSecondary (95). Bind its process ID,
connection ID, election ID and int64 topology counter with `hello`.

[Force a stepdown](https://www.mongodb.com/docs/v8.0/reference/command/replSetStepDown/)
for 120 seconds. Exercise both explicit zero catch-up and the implicit
zero for force. Require a [successful ping](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/no_disconnect_on_stepdown.js#L31-L39).
The same member must advertise a secondary with no primary address
or election identifier. Its local status and sole self entry must agree.
In separate schedules check the following effects.

* A write fails with NotWritablePrimary (10107) and a default read
  fails with NotPrimaryNoSecondaryOk (13435). Require the current
  [topology version on both errors](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/notprimary_errors_return_topology_version.js#L16-L22).
  A secondary read returns the exact seed and first insert.
* Open a collection stream before stepdown. Issue its first `getMore`
  on the secondary. Repeat with stepdown between two `getMore` calls.
  The [stream test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/change_stream_stepdown.js#L38-L79)
  uses a larger replica set. Here the demoted member is the only copy.
  Require the surviving cursor, the queued insert and its document.

Set the freeze period to zero. Measure from before sending stepdown
through the unfreeze acknowledgment. Fail if 120 seconds have elapsed.
This makes the observation independent of natural timeout. In the
[release election sequence](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/awaitable_hello_stepdown_stepup.js#L26-L92),
counter offsets are relative to the first primary response.

| Counter offset | Writable | Secondary | Primary address |
|---:|---|---|---|
| 0 | Yes | No | Self |
| 2 | No | Yes | Absent |
| 3 or 4 | No | Yes | Self |
| 5 | Yes | No | Self |

Offset 1 precedes stepdown completion and has no scheduled sample.
Poll after unfreezing. Allow skipped or repeated intermediate phases.
Reject a counter regression or a changed process or connection.
Require the final writable state with a strictly greater election ID
in unsigned byte order. Recheck status. Write a new document and on
each open stream observe its insert, an empty batch and successful
closure. Read back the entire sorted collection in every schedule.
No rejected write may appear. This covers an idle stream at stepdown.
An operation already waiting for events needs its own interruption
schedule.

### Oplog notes and limits

The [oplog model](mongo80/oplog.py) uses an empty private set with
an explicit initial capacity of 64 MiB. For each [oplog note](https://www.mongodb.com/docs/v8.0/reference/command/appendOplogNote/),
the marker is initially absent. On success find one no-op with the
exact payload, an empty namespace, a term, wall time and a unique,
increasing timestamp. Verify the application data after both notes.
A rejected request on a non-admin database leaves no entry.

Use scaled and unscaled `collStats` on `local.oplog.rs` to check the
configured cap. This says nothing about physical disk space or
truncation past the majority commit point. After setting a positive
minimum retention, require the corresponding `serverStatus` field.
Reject negative retention and requests below the stated minimum size
without changing the corresponding setting.

The [command](https://www.mongodb.com/docs/v8.0/reference/command/replSetResizeOplog/)
calls 990 MB the minimum. The [procedure](https://www.mongodb.com/docs/v8.0/tutorial/change-oplog-size/)
requires a larger value. The [release validator](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/resize_oplog.idl#L41-L54)
uses an inclusive lower bound. Require success at 990, verify capacity,
reject 989 with BadValue and verify 990 MiB still applies.

The [startup option](https://www.mongodb.com/docs/v8.0/reference/program/mongod/#std-option-mongod.--oplogSize)
and command pages describe different stages in the member's life.
Start each member with a 64 MiB oplog. Resize it to 1024 MiB, verify
that capacity and flush. For an [orderly stop](https://www.mongodb.com/docs/v8.0/tutorial/manage-mongodb-processes/),
send SIGTERM and require exit status zero. Reopen the same data and
address, wait for a writable primary and require the resized capacity
in bytes and MiB. Exercise separate restarts with the original size,
no size option and the updated size.

After forced interruption using the original options, check for either
the startup capacity or the new capacity and record the stronger
persistence prediction separately. Repeat with an explicit flush.
Retention under disk pressure, actual truncation and replication lag
remain open.

### User write blocking

In the [model](mongo80/write_block.py) a replica starts with no block.
An authorized enable sets a reason, defaulting to `Unspecified`. On
a second enable with a different reason, require `IllegalOperation`
with both reasons and preserve the current reason. The [command](https://www.mongodb.com/docs/v8.0/reference/command/setUserWriteBlockMode/)
describes a reason conflict on enable and specifies an optional
reason. The [release declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/set_user_write_block_mode.idl#L44-L51)
requires the original reason on disable. Omitting it requests the
default value. If either the default or an explicit value conflicts,
require error 20 with both reasons, retain the block and allow release
with the original reason. Keep the omitted-reason release prediction
as an additional check on both wire and C calls.

Model write control and bypass as separate cluster privileges. An
authorized ordinary writer can insert, update and delete through the
C driver until the block is active. During the block each of those
calls must fail with `UserWritesBlocked` and preserve every document.
The reader can still see an authorized bypass insert. Bypass alone
cannot disable the block. On release the deferred application action
is attempted again by the caller and takes effect once. These cases
do not address multi-member coordination, transactions crossing the
barrier, background work or full DDL and pipeline coverage.

### Cluster parameters

The [catalog](mongo80/cluster_parameters.py) maps two names to independent
values. On a fresh private replica,
[`defaultMaxTimeMS.readOperations`](https://www.mongodb.com/docs/v8.0/reference/cluster-parameters/defaultMaxTimeMS/)
is zero and
[`changeStreamOptions.preAndPostImages.expireAfterSeconds`](https://www.mongodb.com/docs/v8.0/reference/cluster-parameters/changeStreamOptions/)
is `"off"`. The generated domains use integer milliseconds up to
60,000 and positive integer seconds up to 3,600 or `"off"`. These
are test bounds.

An authorized [setter](https://www.mongodb.com/docs/v8.0/reference/command/setClusterParameter/)
on the primary changes a single named setting. Require rejection
outside admin and for a duration string such as `"100 seconds"`.
Each rejection preserves both values. The
[standalone release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/change_stream_options.js#L69-L84)
performs a change and reads it back. Verify an unconfigured server,
change one value, read both, reset and read both again. Test the
standalone exclusion in the manual independently.

For a request containing two valid settings, precompute three distinct
catalogs. Rejection requires the original catalog. Success requires
exactly one requested effect. Test both field orders. The declaration
specifies a single parameter and supplies no tie-break for compound
input. Preserve the stronger prediction of rejection and no change as
two separate checks against the command and the readback.
After a successful change and an explicit flush, restart the replica,
wait for a primary on a new connection and verify both values.

The [getter](https://www.mongodb.com/docs/v8.0/reference/command/getClusterParameter/)
reads cached values on this member. For a name or an array of distinct
names, require exactly one entry per requested name. A wildcard includes
both modeled settings and allows other distinct accessible settings.
Order is free. Neither modeled setting is flagged for omission from
full-time diagnostic data capture. Check both Boolean values of
`omitInFTDC`. The [query settings isolation test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/query_settings_through_cluster_parameters.js#L41-L77)
excludes `querySettings` even with an active configuration. Require
`NoSuchKey` for direct access by name, list or setter and verify the
separate query settings catalog before and after the denied operations.
After a change, require BSON int64 for the timeout. On a replica
require the timestamp shown in the example with `$clusterTime`. The
[parameter time declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/cluster_server_parameter.idl#L47-L54)
has an uninitialized default. On a standalone without a cluster clock
permit absence and check any supplied logical time. Require integer
seconds for a numeric image lifetime.
The authenticated C history permits each principal only its assigned
command. After both cross-permission attempts the reader must still see
the original setting.

These checks address the parameter catalog. Parameter
propagation, sharded deployments, role defaults and audit configuration
need separate rules and observations.

### Read time limits

The [budget function](mongo80/read_limits.py) selects an explicit
`maxTimeMS` first. With no explicit limit use
[`defaultMaxTimeMS`](https://www.mongodb.com/docs/v8.0/reference/cluster-parameters/defaultMaxTimeMS/)
for find, count, distinct, dbHash and read-only aggregation unless
the caller has [default timeout bypass](https://www.mongodb.com/docs/v8.0/reference/privilege-actions/#mongodb-authaction-bypassDefaultMaxTimeMS).
Zero denotes unlimited processing. Write pipelines are exempt from
the default. An explicit deadline still applies.

For the four ordinary query witnesses, an unbounded scan filters
256 rows. For each row count integers in the half-open interval
`[0, upper)` above its `edge`. Only the first row has 1,023 matches.
Run the control with a distinct comment and require
[`system.profile.millis`](https://www.mongodb.com/docs/v8.0/reference/database-profiler/#mongodb-data-system.profile.millis)
of at least five for that comment. This is an experimental precondition
on the workload. It gives no guarantee about timer precision. On this
workload require error 50 at a one millisecond budget, then require
the complete result for explicit zero. The authenticated C calls also
check expiration with a read-only role, successful bypass with root,
expiration for root with an explicit limit and ordinary reads after
reset. No transport error can satisfy an expiration.

On the unrestricted member check the absence of authenticated users
and require the complete result without an explicit deadline. Retain
the default expiration prediction as a separate comparison. On the
authenticated member a positive override of 50 seconds must succeed
for the same read. Using a readWrite user, require the read prefix
of an aggregation to expire under the short default. Following the
[release aggregation tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/default_max_time_ms_aggregate.js#L64-L103),
require that prefix with `$out` or `$merge` to succeed. Check that
replacement removes a pre-existing unrelated row and merge preserves
it. The one millisecond explicit limit still applies. Repeat identical
writes to avoid assuming atomicity across an interrupted merge.

For `dbHash`, create 16,384 rows on the member with a one KiB field
each. Confirm the count. Require at least five milliseconds reported
by the server for an unrestricted control. Bind both digest values
and the collection UUID. A principal with only the database's
`dbHash` privilege must hit the one millisecond default. A longer
explicit limit, the bypass principal and a reset default must permit
the original digests and UUID. Require expiration with an explicit
one millisecond limit even on the bypass connection.

On a single voter, a timestamp 60 seconds beyond an issued snapshot is
an unissued time. The
[snapshot manual](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/#read-concern-and-atclustertime)
discusses waiting for a lagging replica. For an unissued time the
[release timestamp check](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/readConcern_atClusterTime.js#L35-L44)
requires `InvalidOptions`. Check admission separately from the original
expiration prediction. Require no data in the rejection and verify the
earlier issued snapshot remains readable. This does not test a delayed
member or a deadline carried into later cursor batches.

### Write concern failures at the client boundary

The [acknowledgement model](mongo80/concern_errors.py) separates an
applied operation from its [reported write concern error](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/read-write-concern/read-write-concern.md#L402-L410).
The driver calls one owned standalone endpoint. A private relay
requires a successful original command reply with no write errors
or concern error. Check that reply against the model. The relay appends
the specified code 79 subdocument to the same reply once and preserves
the other BSON elements byte for byte. The published failpoint setup
has partial credit. No server failpoint is installed.

For CRUD the C call fails, identifies the write concern domain and
retains result counts. Inserted documents remain visible. Bind each
generated ObjectId at command start and check it again in the single
insert result and later read. For find-and-modify on an empty collection,
preserve the no-match fields alongside the error. For a pipeline writing
to another collection, surface the error on iteration with no rows.

The collection bulk returns server id zero and one inserted document
in its counters. Its write error array is empty. The client bulk
returns a result and an exception. Only the concern error list contains
an issue. Recheck both insert effects through the read API.
The [source audit](../../../tests/mongodb/contract/published_concern_errors.py)
distinguishes assertions of failure alone from assertions on codes
or the contents of the bulk exception.

The [catalog extension](mongo80/concern_catalog.py) uses fresh handles
to check whether each change took effect. For a rename, a failed C call
keeps the original collection name on the handle. Lookups must show that
the server moved the namespace. For a database drop, set up a private
database and a same-named collection in a second database. Verify only
the former was removed. For an index change, list the remaining indexes
after the failure. The [wildcard selector](https://www.mongodb.com/docs/v8.0/reference/command/dropIndexes/)
is passed to the single-index public function. The [supplemental
helper](mongo80/driver_helpers.py) creates the published index,
invokes the plural drop function and checks for a write concern
exception with code 79 and a catalog containing only the identifier
index. The pinned C runner omits the plural helper.

The [file and map-reduce cases](mongo80/concern_files.py) cover two
different points in an upload. Bind the file id generated on open.
With the default chunk size, five input bytes stay buffered until close.
Fail the acknowledgement for either the partial chunk or the following
file document. Require a nonzero close status and check the stored error
with the bucket stream getter. The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L2812-L2850)
aborts after the failed close. Check both collections. Abort deletes
the uploaded chunks. Metadata that was already inserted remains.
For file deletion by id, stop after the files collection error.
By-name deletion first queries the matching ids. Rename uses either
an explicit id equality or a filename for the multi-update.
For [file deletion by name and the two renames](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/read_write_concern/write-concern-errors/gridfs.json#L173-L289)
also invoke the bucket methods under the installed control. Require
one entry, error 79 and the expected persisted change despite the
failed acknowledgment. Check the chunks independently.

The [published map-reduce input](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/read_write_concern/write-concern-errors/mapReduce.json)
emits key zero and the value of `x` plus one per row. Sum the emitted
values and replace the named output. The raw command must publish
35 for inputs 11 and 22. The C collection write command must also
surface the injected acknowledgement failure and preserve the output.
The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L147-L156)
skips the optional collection method. Exercise it once through
[PyMongo 3.13](https://pymongo.readthedocs.io/en/3.13.0/api/pymongo/collection.html#pymongo.collection.Collection.map_reduce)
on a fresh standalone. Require a write concern exception with
code 79, one entry into the fault and the same stored output.
Verify both original input rows through a separate client. These
supplemental calls add no method to the C API.

### Waiting for acknowledgment

The [three-member test](mongo80/retry_timeouts.py) uses the
[release retry schedule](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/retryable_write_concern.js#L27-L81).
Pause both secondaries before the first request and verify each has
entered the pause since activation. With the same session, transaction
number and payload, send five requests on connections A, B, A, A, B.
Advance both connections with unrelated local writes between attempts
three and four. Require a majority deadline of 200 ms on each attempt.
The reply must report code 64, a true timeout flag and the effective
client-supplied concern. The pinned release calls this code
WriteConcernFailed. The manual calls it WriteConcernTimeout.

| Request | Further observations |
|---|---|
| Insert, increment, delete, upsert and return the new value | Same result on retries, including the upserted identifier. Require each change exactly once. |
| Commit a transaction, prepared or ordinary | Command success on every attempt. Both inserted rows become visible. |
| Prepare a transaction | A single stable timestamp. After replication resumes, abort with majority acknowledgment. Neither row becomes visible. |
| Abort a prepared transaction | First command succeeds. Each retry returns NoSuchTransaction alongside the acknowledgment error. Neither row becomes visible. |

Resume both secondaries after each group and require a marker write
confirmed by all members before reading the complete relation at
majority on B. Preparation and replication controls are private fixtures.

Then take a baseline of the primary's
[`metrics.getLastError`](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#mongodb-serverstatus-serverstatus.metrics.getLastError).
For each insert require the cumulative sum of the following
[counter changes](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/server_status_metrics.js#L185-L254).
Use a local acknowledgment for changes to the default.

| Concern | Row effect | Waits | Timeouts | Default timeouts | Default unsatisfiable |
|---|---|---|---|---|---|
| One | Applied | 0 | 0 | 0 | 0 |
| Negative | Rejected before application | 0 | 0 | 0 | 0 |
| Two, replication active | Applied | 1 | 0 | 0 | 0 |
| Four, explicit | Applied, code 100 | 1 | 0 | 0 | 0 |
| Two, secondaries paused, explicit | Applied, code 64 | 1 | 1 | 0 | 0 |
| Two, secondaries paused, inherited | Applied, code 64 | 1 | 1 | 1 | 0 |
| Four, inherited | Applied, code 100 | 1 | 0 | 0 | 1 |

Check the explicit four-member case both before and after pausing
replication. Require the provenance on each error, then verify all
seven applied rows and the absence of the rejected key.

### Counting distinct regions

After an all-member write, bind the committed configuration version.
In the next version tag the primary and one follower `region: "us"`
and the remaining follower `region: "eu"`. Configure direct replication
from the primary and [a custom write mode](https://www.mongodb.com/docs/v8.0/reference/replica-configuration/#mongodb-rsconf-rsconf.settings.getLastErrorModes)
named `multiRegion` requiring two distinct region values. Require all
three greetings to show the revised version and their own tag.

The [default and operation test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/dont_set_invalid_rwconcern.js#L20-L54)
checks majority, one, true, the string `"1"`, an unknown name and
the configured name. A Boolean fails to parse. Both unknown strings
produce code 79. A failed setter leaves the persisted default intact.
For an insert the two unknown modes leave applied rows.

Pause only the remote follower. Two local acknowledgments remain
obtainable. Bracket the explicit and inherited regional requests with
these successful writes. Require both regional requests to time out,
the two effective concerns to carry different provenance and the
local follower to see both rows. The remote follower still has its
earlier rows. Resume it, check explicit and inherited regional success
and then require identical majority reads from all three members
after the final write's operation time.

### Global concern defaults

The [settings state](mongo80/defaults.py) consists of two independently
optional defaults and a revision. A successful
[`setDefaultRWConcern`](https://www.mongodb.com/docs/v8.0/reference/command/setDefaultRWConcern/)
changes only supplied defaults. Clearing a configured write concern is
forbidden. Clearing the read concern restores the implicit local level.
Reject unsupported read levels, unacknowledged defaults and requests
with neither setting. A rejected request preserves both defaults and
the last update metadata.

[`getDefaultRWConcern`](https://www.mongodb.com/docs/v8.0/reference/command/getDefaultRWConcern/)
selects disk by default or cache on request. On a single primary,
check each origin and bind the modification timestamp and date on
the first read of a revision. Require both values again on later
reads of that revision. Local cache refresh dates vary. The
[8.0 getter tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/read_write_concern_defaults_commands_api.js#L125-L162)
require a cache date even before the first update. Require the
`inMemory` marker on a cached read and its absence on a disk read.
The reply includes the effective implicit settings of local reads and
majority writes in this profile. Check the omission reading separately.

For an insert, an explicit write concern takes precedence over the
global one. Two acknowledgments cannot be satisfied by one member.
Require a write concern error, its effective settings and any reported
provenance, then verify the successful insertion by reading the data.
The C simple command returns settings on `admin`. The
[direct OP_MSG connection](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection.md#L794-L810)
to a replica member uses `primaryPreferred` for these generic calls.

The [replication model](mongo80/default_propagation.py) binds the
logical timestamp and modification date at each successful setter.
The next timestamp must increase. Use equality to identify the
modification date of a revision. Neither date is a recency test.
Local refresh dates belong to individual members and may differ.

On [three data-bearing voters](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/read_write_concern_defaults_propagation.js#L6-L19),
change both defaults twice, with an explicit majority acknowledgment
for the setter. A majority does not imply all three copies are current.
For each secondary, permit a complete previous revision while waiting
for the new one. Check the values, sources, cache marker, timestamp and
modification date together. Reject mixtures and command errors immediately.
Use the [two-minute test window](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/read_write_concern_defaults_propagation_common.js#L81-L125)
per observation. This bounds only the experiment. Read through the cache first on one secondary and through
disk first on the other. Reject secondary setters. Repeat all six reads
without a stale alternative. Step down the primary under the controlled
[election schedule](mongo80/voters.py), check the same revision on
all members, then publish a third revision from the new primary.

For [startup](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/read_write_concern_defaults_startup.js#L12-L36),
flush a single primary before stopping it. Re-elect it on the same
files. Read the cache before the disk getter, retaining only the
two update values across the restart. Check the inherited and explicit
write concerns with actual inserts. Change both settings, reject an
attempt to clear the write default, then repeat the flush, restart
and readback with the second revision. No startup fault is injected.

#### Read isolation during replication lag

The [three-voter schedules](mongo80/read_isolation.py) run on private
replica sets. Require the seed on every voter using majority reads
bounded below by its write time `S`. Stop both secondary replication
producers and verify both pauses before writing a second row at `T`
with a primary acknowledgment. Resume both producers before writing
the third row at `U` with three acknowledgments. Bind all operation
times from insert replies and require `S < T < U`.

* During the pause local reads see the second row only on the primary.
  The [snapshot tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/read_concern_snapshot_uses_committed.js#L31-L80)
  run find and aggregate on all three members. Untimed snapshots and
  snapshots at or after `S` return exactly the seed. Each server-selected
  time lies in `[S, T)`. Pinning to `T` or placing the lower bound at
  `T` fails with MaxTimeMSExpired (50). After a majority read at or
  after `U` succeeds on a member, recheck the three historical prefixes
  and the full data at a newly selected time on that member.
* With a [global majority default](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/cwrwc_default_with_after_cluster_time.js#L24-L89),
  find, aggregate, count and distinct report only the committed seed
  until replication resumes. An explicit local read on the primary
  can see the second row. With `afterClusterTime: T`, explicit majority
  and a missing level both require expiry. Check the same rule with
  the insert's session identifier. Repeat the bounded reads after
  replication and require the final state. A rejected request cannot
  return partial results. These deadlines bound the requests without
  asserting an exact wall-clock duration.
* For a successful find with a time but no level, check one increment
  of [readConcernCounters.nonTransactionOps.noneInfo.CWRC](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/cwrwc_default_with_after_cluster_time.js#L91-L163).
  With a majority default the increment belongs to majority. With
  an available default the inherited level becomes local.
* In a separate deployment pause only one secondary. Confirm a
  [revision change](https://www.mongodb.com/docs/v8.0/reference/command/setDefaultRWConcern/#replica-sets)
  on the two active members. Read the old read and write defaults,
  revision time and modification date on the paused voter, alternating
  cache, disk and cache. Only after release may that voter converge.
  Verify the new revision via both paths on every member.

#### Read-only transactions during replication lag

On the primary, match the insert's `opTime.ts` and `operationTime`
at `T`. A majority read outside a transaction with that lower bound
must expire. Run the [read-only transaction sequence](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/afterClusterTime_committed_reads.js#L24-L73)
once with majority and once with snapshot. Start with a sorted find
at or after `T`. Require both rows even though the new write has
only a primary acknowledgment. The read succeeds before the majority
commit point reaches `T`. A majority commit with a one-second command
deadline requires MaxTimeMSExpired (50). The [transaction API](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/transactions-convenient-api.md#L264-L271)
allows a command error with `ok: 0` or a write concern error with
`ok: 1`. Require code 50, its name and a nonempty message in the
corresponding document. Reject mixed envelopes, item errors and an
ordinary write concern timeout (64).

After resuming replication, confirm the third row at or after `U`.
Start another transaction on the same session with a larger int64
transaction number and the original lower bound `T`. Require all
three rows, a successful majority commit, a local read on the primary
and majority reads on each secondary.

#### Read defaults through a router during replication lag

The [routed variant](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/cwrwc_default_with_after_cluster_time.js#L206-L267)
uses a fresh three-voter config shard. Verify membership before
placing the database on the sole shard. Use the router for session
management, default changes, writes and application reads. Check the
seed directly on the secondaries. Read concern counters come from
the shard primary. Pause both secondaries at the write boundary
and keep the same four commands, causal floor and expected prefixes
as in the direct session. Verify inherited majority and explicit
local reads separately, then release the pause and check the original
lower bound again. These schedules keep the primary stable during the
pause. Concurrent elections remain a separate deployment question.

#### C sessions during replication lag

The [C application](mongo80/isolation_client.py) uses libmongoc with
three seeds, a replica set name and retries disabled. Submit a majority
read default. Insert the seed in a setup session with three acknowledgments.
In a new session stop both producers before inserting the next row with
one acknowledgment. Submit both write options as 32-bit integers.
The [driver encodes](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-concern.c#L289-L312)
numeric `w` as int32 and positive `wtimeout` as int64 in each started
command. Match the operation time of the succeeded event
to the [session getter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_session_get_operation_time.rst#L11-L16).
Require a nondecreasing time at the next sample after every cursor,
including a cursor which ended in an error.

For both find and aggregate inspect the session ID, time limit, query
and [read concern](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/causal-consistency/causal-consistency.md#L252-L263)
on the sole started command. With causal consistency, use the session's
latest operation time as the lower bound. With it disabled, omit the
bound and omit the whole concern when there is no explicit level.

| Collection read level during the pause | Causal session | Noncausal session |
| --- | --- | --- |
| Unset, inheriting majority | Deadline | Seed only |
| Majority | Deadline | Seed only |
| Local | Both rows | Both rows |

Every deadline requires zero rows, server-domain code 50 and a
[cursor error document](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_cursor_error_document.rst#L19-L32)
with the same server code. Resume replication and require the causal
find and aggregate to see both rows in the original session. In each
program a final independent session writes a third row with three
acknowledgments and reads the whole collection locally.

#### Routing and rejection

The [endpoint cases](mongo80/default_admission.py) separate an
ordinary data shard from the primary that also serves as the
configuration server. The [8.0 command tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/read_write_concern_defaults_commands_api.js#L274-L354)
supply distinct rejection codes.

| Recipient on `admin` | Getter | Valid read default change |
|---|---|---|
| Standalone | 51300 | 51300 |
| Replica set secondary | Can lag | 10107 |
| Ordinary data shard primary | 51301 | 51301 |
| Replica set primary | Current | Apply |
| Router | Can lag | Persist through the configuration server |

For [two routers](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/read_write_concern_defaults_propagation.js#L17-L23)
alternate the writer and acknowledge each change with majority.
Compare the update with the database and cache on the configuration
primary. At the other router, query the cache **before** a lookup
that may refresh it. Repeat at the writer. In each two-minute
observation window accept only the preceding revision until the
current one arrives. The second round through both routers requires
the current version immediately. Keep this process pair private
to the experiment.

On a replica set primary, install both concerns, then exercise
the [release rejection cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/read_write_concern_defaults_commands_api.js#L56-L122).
A string cache flag or scalar concern returns 14. Missing settings,
unacknowledged writes, disallowed levels and time selectors return
2. An unrecognized level allows 9 or 2. Clearing a configured write
concern returns 20. After each failure compare both getter paths
with the revision established before any rejection.

For the direct replica connection and the standalone, replay the
commands through [the C simple command](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_command_simple.rst#L11-L47).
Require one started event per operation, with the supplied settings
and no inherited concerns. On failure check a false return, a
nonempty error and the command reply separately. On the replica
set the post-error getters still have to match both revision fields.

## Role administration

The [local catalog](mongo80/roles.py) models acyclic user-defined
[roles](https://www.mongodb.com/docs/v8.0/core/authorization/) in a
private, ordinary database with access control disabled. Direct grants
are a relation on database, collection and CRUD action. A blank collection
means the ordinary database resource. A role's effective grants are the
union of its own grants with those of every reachable parent. Removing
one edge of a diamond preserves a grant reachable along the other edge.
Grant and revoke edit the named entries. Revocation requires the exact
resource. An update replaces supplied lists and preserves omitted ones.

[`rolesInfo`](https://www.mongodb.com/docs/v8.0/reference/command/rolesInfo/)
returns direct and inherited roles, optionally with privilege relations
and authentication restrictions. Compare actions independently of their
grouping by resource. Check named, qualified, array and all-role
selectors, built-in visibility, loopback address restrictions and the
count of user roles removed. A C client exercises an inheritance graph.
A durable history flushes the catalog and reopens the store before
reading it again. The [built-in role profile](#local-built-in-roles)
covers selected privilege definitions, live permission checks and
membership changes.

**Roles inherited across databases**

The [qualified graph](mongo80/qualified_roles.py) identifies a role by
the pair of database and name. The two application databases each have
a role called `view` that permits reading only their own `reports`
collection. Under the [inheritance rules](https://www.mongodb.com/docs/v8.0/reference/command/grantRolesToRole/)
the admin database can combine them and inherit from that combination
again. A role on either application database cannot include a role on
the other one. Reject creation, grant and replacement across that
boundary and reject an edge that closes a cycle in admin. Compare all
parents, reachable roles, direct grants and effective grants after
each attempt.

For a role, start with its immediate parents and repeatedly add their
parents. For a user start with the directly assigned roles. Include a
grant once if any role on a remaining path contributes it. Deleting
one path can leave the grant intact. Dropping a role removes references
from both accounts and roles. Clearing a database removes references to
every role defined there, preserving any namesake on another database.
See the [release cleanup tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/role_management_commands_lib.js#L302-L441).
Recreating the same name leaves those references absent until a new grant.

Use the same graph edits and targeted account reads on the wire and
through the C driver. Keep the user UUID constant, omit credentials
and compare the exact direct and inherited sets. On a private primary
keep the administrator, reader and writer connected separately. A
single writer inserts a different marker in each collection. At every
snapshot the original reader must see each permitted marker and get
Unauthorized on each inaccessible collection. Compare current roles
and direct assignments [separately](#permission-changes-between-cursor-batches).
An [explicit cache flush](https://www.mongodb.com/docs/v8.0/reference/command/invalidateUserCache/)
must preserve the resulting state.

**Role changes through two routers**

The [router program](mongo80/router_cache.py) uses two private TLS
routers with the same configuration server. Keep an administrator
and the same reader connected to each router through separate
libmongoc clients. On the first router give a role the cluster
`listDatabases` action. Remove the reader's membership, restore it
and finally revoke the action. All four changes must take effect
immediately on the first router.

On the second router apply the [release propagation test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/mongos_cache_invalidation.js#L90-L176)
in two passes. After an administrator flush, require the latest
identity, role and privilege state on the very next read. Repeat all
four changes with no manual flush. Configure the second router's
[invalidation interval](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.userCacheInvalidationIntervalSecs)
to five seconds. Allow up to fifteen seconds from the first remote
probe to see the new state. This is the release test's observation
window. Only an exact match of the preceding state and its successful
command event permits the same probe to be issued again. Once the
new state arrives, require a second consistent read at both routers.

Exercise each authorization decision with
[`listDatabases`](https://www.mongodb.com/docs/v8.0/reference/command/listDatabases/).
The name filter matches no database. Restricting the listing to
authorized databases must succeed. An unrestricted listing requires
the [cluster action](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/list_databases_base.js#L74-L97)
even for this empty result. Check Unauthorized and a failed C return
when the role or the action is absent. Concurrent conflicting edits
and longer propagation chains remain open.

The [resource cases](mongo80/role_resources.py) exercise registration
of read-only grants with no user assignment. On the private server
check a cluster resource, the internal universal selector and four
bucket scopes. A named database and an exact bucket selector survive
serialization. With `system_buckets`, an omitted database and an empty
one select the same databases. Require the implicit form on output
using the release
[privilege round trip](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/auth/privilege_parser_test.cpp#L212-L304).
Keep an explicit empty bucket string when the selector covers all
buckets. Check replacement, repeated grant, exact revocation and
removal. A malformed resource must leave no new role and preserve
an existing role. An ordinary database cannot define a cluster-wide
grant. These cases establish role metadata only.

## User administration

The [account model](mongo80/users.py) uses a database and username as
the lookup key. A named [`usersInfo`](https://www.mongodb.com/docs/v8.0/reference/command/usersInfo/)
read binds a system UUID. Keep it through metadata replacement,
password replacement, role changes and recovery. After removal and
recreation require a fresh UUID. A restart can retain only explicitly
declared, previously bound user identifiers. Runtime handles expire.

Exercise all five selector forms, including a shared name in two
databases. Public output omits credentials and, on request, custom
data. Check effective actions against the role graph. Direct membership
and derived grants are distinct. Listing every user excludes privilege
and restriction expansion. Filter public fields with match semantics.
[`updateUser`](https://www.mongodb.com/docs/v8.0/reference/command/updateUser/)
can reduce the mechanism list alone. Expanding it requires a new
password. The contract tests selection and metadata, leaving
authentication to a separate profile.

An account password is a runtime-only input on a private local server.
No check requests a stored verifier. The
[monitoring rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L131-L163)
requires a completely empty started-event body for `createUser` and
`updateUser`, including metadata-only updates. Check the public caller
reply independently. These histories do not test transport protection.

## Access control over TLS

The [secure profile](mongo80/secure.py) enables authorization and
[requires TLS](https://www.mongodb.com/docs/v8.0/reference/program/mongod/#std-option-mongod.--tlsMode).
A client can validate the loopback endpoint using its private authority
and run `hello` without presenting a client certificate. Use the
[localhost exception](https://www.mongodb.com/docs/v8.0/core/localhost-exception/)
to initiate a private set when applicable and to create the first
administrator after the member becomes writable.

Every subsequent connection is a new C client. The application checks
the selected account and authentication source with
[`connectionStatus`](https://www.mongodb.com/docs/v8.0/reference/command/connectionStatus/).
Exercise explicit and [negotiated authentication](https://specifications.readthedocs.io/en/latest/auth/auth/)
on accounts configured only for SCRAM-SHA-256. The check observes
identity and permissions after authentication. It does not inspect
the handshake transcript or infer successful login from construction.

For a local user, let G be the union of collection and action pairs
reachable through its assigned roles. On a new connection require
`showPrivileges` to represent G exactly. For `insert` and `find` on
ordinary collections in this database, apply the document transition
only when (collection, action) belongs to G. Otherwise require code 13,
a false C return and a populated error. Re-read the allowed collection
after every denied insert. A grant followed by revocation tests both
directions of membership change across new connections. TLS rejection
and multi-member authentication remain open. Certificate replacement
has a separate schedule.

### Local built-in roles

The [role model](mongo80/builtin_roles.py) checks the [built-in
roles](https://www.mongodb.com/docs/v8.0/reference/built-in-roles/)
in an ordinary database. For an assigned role set R, the effective
actions at a resource are the union of the actions granted by each
member of R at that resource. An empty collection name on the database
resource covers ordinary collections only. Require the same rule on
the role metadata returned by `rolesInfo` and on the user privileges
returned by `connectionStatus`. For `read` use the complete [release
assertions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/builtin_roles.js#L53-L88)
including `planCacheRead` on both the ordinary database and `system.js`.
For the other four roles restrict comparison to the declared actions
and resources in `privileges`. Check lack of an action as well as
its presence. Reject a grant on another database.

| Role | Ordinary documents | Index list | Create and drop indexes | Additional reads |
|---|---|---|---|---|
| `read` | Read | Yes | No | `system.js` |
| `readWrite` | Read and write | Yes | Yes | `system.js` |
| `dbAdmin` | None | Yes | Yes | `system.profile` |
| `userAdmin` | None | No | No | Other roles |
| `dbOwner` | Read and write | Yes | Yes | Both system collections and other roles |

All principals can inspect their explicitly assigned roles. Use
`viewRole` to determine access to another role. Check a sorted
read-only pipeline, count and distinct under the same `find` action.
Use the corresponding [write actions](https://www.mongodb.com/docs/v8.0/reference/privilege-actions/)
for insert, update and delete. The atomic update with a returned image
also requires `find`. With no applicable grant require code 13, a
failed C call and no data or index change. Use a separate observer
client for readback. Repeat a read and insert against a collection of
the same name with different initial contents in a second database.

Keep three distinct libmongoc clients on the direct primary. The
administrator changes a single membership at a time while the subject
and observer keep their original clients. Require the next read,
insert, index listing and identity check to reflect the new union.
For example, revoking `read` while retaining `readWrite` preserves both
read and write access. Revoking both removes access. This is an
inference for sequential calls from the manual and the [cache
invalidation test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/user-cache-invalidation.js#L91-L107).
No assumption about client construction implies socket continuity.
The profile excludes delayed replication and races within a command.

### Permission changes between cursor batches

The [cursor role histories](mongo80/cursor_roles.py) keep a direct
primary, an administrator and two authenticated owners. Each owner
opens a sorted find cursor with one row per batch and observes the
first row. Require a distinct live cursor identifier and an implicit
session per owner. Between the first and second rows the administrator
changes a direct membership, parent edge or collection action. One
owner receives read access through the edited path. The other has a
separate direct grant.

For each original owner and session, recalculate the effective grants
when issuing [`getMore`](https://www.mongodb.com/docs/v8.0/reference/command/getMore/).
Revoking and restoring a path before this point preserves the read.
So does retaining a second path or removing only an insert action.
Require the second sorted row and a clear cursor error state. With no
remaining `find` grant on this collection, require no row, then
Unauthorized from the cursor error accessor. A clean exhaustion or
CursorNotFound is a different result. This extends the [release
examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/getMore.js#L155-L216)
for index and aggregation cursors to a simple unbuffered find.
Check current identity, role names and exact effective grants after
each continuation and compare a new find to the same permission rule.

At both edges the administrator checks [`usersInfo`](https://www.mongodb.com/docs/v8.0/reference/command/usersInfo/)
with expanded privileges. Bind the same user UUID across the edit.
For a direct set R let H include R and all reachable parents.
The [release check](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/connection_status.js#L49-L69)
requires the granted role to appear and leaves the other roles
unspecified. Interpret the current roles reported on the connection as
H using the [inheritance rule](https://www.mongodb.com/docs/v8.0/core/authorization/).
Where H differs from R check the direct-only reading independently
against the very same response. Both require the complete action set.

### Logout

The [logout histories](mongo80/logout.py) cover the
[deprecated command](https://www.mongodb.com/docs/v8.0/reference/command/logout/).
On an anonymous TLS connection before account creation require a
successful no-op under the localhost exception. On an
authenticated C connection first verify the user's read privilege.
Issue logout against the authentication database. Before opening any
new client, require empty user and role lists and denial of the same
read, then repeat. After the first logout the caller has no grants and
the localhost exception has ended. For a repeated attempt predict
denial under the [general access rule](https://www.mongodb.com/docs/v8.0/reference/program/mongod/#std-option-mongod.--auth).
The [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/logout_deprecated.js#L20-L30)
authenticate again before each successful command. The [method specification](https://www.mongodb.com/docs/v8.0/reference/method/db.logout/)
defines the identity effect without specifying the status for this
case. A fresh client may still log in as the reader.
This case checks the documented example and no-op behavior. Use
connection closure in new applications.

### Address restrictions

For a single restriction document, check the client and server
addresses against their respective lists. Each supplied list must
contain a matching address or network. The [IPv4 model](mongo80/address_rules.py)
checks one such document on the user and one on an inherited role.
Both must admit the connection. The positive TLS history uses private
loopback endpoints and verifies role membership and access, including
denial of an insert. Other address pairings are offline predictions.

Separately exercise [role creation](https://www.mongodb.com/docs/v8.0/reference/command/createRole/)
and [user replacement](https://www.mongodb.com/docs/v8.0/reference/command/updateUser/).
Read back the exact address documents, privileges and identity after
each mutation. Multiple documents on one principal, IPv6 and
authentication refusal for incompatible addresses remain open.

### Certificate users

The [certificate login model](mongo80/certificate_users.py) uses a
temporary authority and separate server and client leaves. The client
has the digital signature usage, client authentication purpose and a
different organization from the server. Follow the
[client certificate requirements](https://www.mongodb.com/docs/v8.0/core/security-x.509/).
The private keys stay in the deployment's temporary directory.

Register the RFC2253 client subject as a [user of
`$external`](https://www.mongodb.com/docs/v8.0/tutorial/configure-x509-client-authentication/)
through a disposable administrator on a separate TLS connection.
In the first deployment assign just the read role on the test database. Subsequent
histories use fresh connections. Check anonymous identity before
the [authenticate command](https://www.mongodb.com/docs/v8.0/reference/command/authenticate/).
Use the [driver conversation](https://specifications.readthedocs.io/en/latest/auth/auth/#mongodb-x509)
with the username omitted or equal to the subject. Supply no password.
The command must report the external database and subject. The same
request without the certificate must fail and leave identity empty.

Require exactly that user and role in connectionStatus. Read an empty
collection, require an insert denial, then read again. Check the loss
of access after logout on the external database. Independently exercise
both login forms with libmongoc. Confirm identity on the first
application request and check the read and insert outcomes. The C
monitor cannot establish the contents of an internal login exchange.

On a separate fresh connection run both subject forms as explicit
application commands using strict API version one. Require an initial
greeting, the external identity in the helper reply, an authorized read
and the original connection number on a final greeting. The C client
sets the version before use. Both greetings and the read must expose
the version fields. The login event must identify the command and
database and hide its full body, including the API fields. Only the
wire case supplies direct field evidence for that command.

Run both identity forms with [client TLS options](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_set_ssl_opts.rst#L20-L35)
and with [pool TLS options](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_pool_set_ssl_opts.rst#L20-L32).
The initial connection string enables TLS but supplies an unrelated
root and no client leaf. Before opening a connection, set the correct
root and leaf and release the caller's copies of the option strings.
A pool receives exactly one setter call before the first checkout.
Test both blocking and immediate checkout. Require the same subject,
role, read access and write denial on the first borrower, then return
it and destroy the pool. No authentication or configuration operation
may appear among the four monitored application commands.

In `x509-resources` use a separate deployment for each of six private
read-only roles. Give the registered subject one role without inherited
roles. Require the single grant in [connectionStatus](https://www.mongodb.com/docs/v8.0/reference/command/connectionStatus/)
only when requested. In the returned bucket selectors omit an empty
database name and keep an empty bucket selector. Derive effective
access from the [resource matching tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/auth/resource_pattern_search_list_test.cpp#L58-L98).

| Action and resource | Permitted probes |
|---|---|
| `serverStatus` on the cluster | Server status with process and clock fields |
| `find` on any resource | Both databases, regular and physical bucket namespaces |
| `find` on `system_buckets` | Only physical buckets matching the optional database and series names |

Use the four combinations of exact and unrestricted selectors for
the bucket probes. Read two different bucket names in each database
and a normal namespace with the first series name. Each authorized
find on these absent collections returns a closed empty cursor.
Require code 13 for the remaining probes and a regular insert.
Verify that the denial preserves the reported action and resource.
After logout repeat a formerly permitted operation and require code 13.

Complex subject escaping, certificate revocation, renewal during a
session and membership authentication remain open.

### Mechanism discovery and session selectors

Create the first disposable account over loopback TLS on a fresh
standalone deployment. Give the account a single credential mechanism.
Request [mechanism discovery](https://www.mongodb.com/docs/v8.0/reference/command/hello/)
for its qualified name, then omit the selector. Require the configured
mechanism alone in the first response and an absent field in the
second. The explicit C calls use structured comments, omit speculative
authentication and expose the request through the started event.
No credential or generated password is part of this projection.

The anonymous connection has no right to interrupt this other user.
Require Unauthorized on a direct user selector, a user pattern and a
role pattern. Re-check the public projection after each rejection.
The authenticated cursor schedules below separately test permitted
termination. On a single replica member, structured comments on
transaction completion leave visibility unchanged. The aborted insert
stays invisible and the later committed insert becomes visible.

## Session ownership

Use the [server session profile](https://www.mongodb.com/docs/v8.0/reference/server-sessions/)
only on the configured replica set. The [session model](mongo80/sessions.py)
tracks active and killed identifiers and a partial map from each live
cursor to its session or to the absence of one. Starting a session binds a
fresh 16-byte BSON UUID. Refresh and end take arrays of these identifiers.
No passage of wall-clock time or immediate cleanup of expired sessions is
assumed. Missing identifiers have no effect on the document data.

For [refreshSessions](https://www.mongodb.com/docs/v8.0/reference/command/refreshSessions/)
distinguish document data from the session records themselves. The manual
describes no effect if no session matches. The [release test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/refresh_sessions_command.js#L54-L87)
accounts for new IDs in the cache limit and in the synchronized store.
Use a fresh replica for each [unknown identifier case](mongo80/session_store.py).
First check that a valid UUID is absent in both listings. Refresh it
alone, four times in one array or alongside a known session. Require one
record with the caller's owner and a BSON date in the local listing.
Start a new marker session after the command. Once its record is stored,
require the original active and newly refreshed records in the store.
Evaluate the manual's empty-result prediction on both observations of
each all-unknown request. The mixed request already has a match.
An empty refresh and ending or killing an unknown session each leave
that ID absent. A separate identifier appears only in listing filters.

For [getMore](https://www.mongodb.com/docs/v8.0/reference/command/getMore/)
the requested session must equal the original session, including absence.
After a mismatch, request cleanup without assuming the cursor survived.
[Killing a session](https://www.mongodb.com/docs/v8.0/reference/command/killSessions/)
closes its associated cursors. Another session can finish its own cursor.
A subsequent use of the killed identifier cannot revive a closed cursor.

For [killAllSessions](https://www.mongodb.com/docs/v8.0/reference/command/killAllSessions/)
and [killAllSessionsByPattern](https://www.mongodb.com/docs/v8.0/reference/command/killAllSessionsByPattern/)
an empty array selects the full active set. The
[pattern declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/session/kill_sessions.idl#L94-L119)
uses the [full session identifier](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/session/logical_session_id.idl#L70-L76)
with both UUID and owner. For complete patterns, select the
intersection of the active set with the union of named identifiers.
Remove precisely the live cursors whose owners are selected and leave
unrelated continuations intact. The C client uses the simple command
helper with incomplete, complete and empty selectors. Each termination history
gets a private member. Before the owner lookup, the private session-store
setup observes a completed synchronization of a probe session into
`config.system.sessions`. Only then create the three sessions and their
cursors within the new cache interval. An election by itself gives no
information about the next cache sync. The
[$listLocalSessions](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/listLocalSessions/#output)
stage with a match on each UUID binds one shared, binary owner. Require
one nonempty result for each lookup without polling. Pass only
this opaque owner as a uid pattern. Every owned cursor must close.

In the authenticated [session cases](mongo80/session_access.py),
start from two users sharing read access. Each owns a separate
session and live cursor with one consumed document and two remaining.
On a third connection use an operator with explicit cluster privileges.
For direct user lists select by the exact pair (name, authentication
database). For a [uid pattern](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/kill_sessions.js#L682-L694)
take the SHA-256 digest of the UTF-8 name, an at sign and the
authentication database, encoded as generic BSON binary. Check that
changing just the database leaves both cursors intact. In a pattern,
`users` and `roles` carry impersonation context. With neither `lsid`
nor `uid`, the [unrestricted pattern](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/kill_sessions.js#L584-L592)
selects both owners. Independently test the reading that these fields
select owners by user or direct role including the database.

- Direct user selection with `killAllSessions` requires `killAnySession`
  when targeting another user. For user and role patterns require both
  [session actions](https://www.mongodb.com/docs/v8.0/reference/privilege-actions/#session-actions)
  on the cluster. If either is missing, require error 13 and preserve
  all cursor bindings.
- On success, remove exactly the selected bindings. Each subsequent
  advance must use the original cursor and session. An unaffected owner
  reads the second document without an error. A closed cursor returns
  no row and the C error document must identify error 43.

Keep the additional cursor continuation test `client.pattern_survives`
on each owner that the manual interpretation would spare.
Inherited roles, changes in membership during a session,
mixed pattern fields, self-service exceptions, prepared transactions,
in-flight operations and clock-driven expiration remain open.

The [anonymous release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/kill_sessions.js#L449-L462)
uses the digest of the empty string for the anonymous owner. Require
the missing-field error 40414 on a UUID-only pattern and re-read all
three cursors on their original bindings. The C helper also receives
the error document. Preserve the command-table success and selected
cursor termination predictions as separate checks. A standalone
`uid` selector has a different scope from a complete `lsid` pattern.

The [C session client](mongo80/session_client.py) uses the
[public getter](https://mongoc.org/libmongoc/current/mongoc_client_session_get_lsid.html)
to bind an explicit session's locally generated v4 UUID. Pass the session
through the public append helper and require its identifier on each
command. An implicit operation binds a UUID on its first event. Both
cases retain the same session on all continuations. Permit pooled reuse
across operations. Retryable writes are disabled for these histories.
Enabling both snapshot and causal consistency or issuing an unacknowledged
write in an explicit session fails before an application command is sent.

## Change streams

The [C position checks](mongo80/stream_positions.py) test
[prose cases 1, 7, 11 and 13](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md#L163-L211)
on a private replica set. Open an empty stream and queue three
matching inserts. In the second case add a fourth insert excluded
by the pipeline. Fetch three events with one `getMore` and compare
the cached position after every call to `next`. The first two
positions must equal the corresponding event identifiers. The last
must equal the post-batch token obtained from the succeeded event.
The final two documents come from the buffer with no additional
command. Verify the cursor close and all writes, including the
filtered row. Use `--suite stream-positions` for these checks.

[Case 14](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md#L212-L226)
requires a nonempty first batch, which excludes the sharded profile.
On a replica, retain the token and timestamp of one insert, close
the stream, and commit two further inserts. The [new watch](mongo80/stream_initial.py)
must initially report the original token with `resumeAfter` or
`startAfter`. With `startAtOperationTime` it must initially
report null. The time is inclusive, so require the original
event and its clock again before both new changes. A token
instead starts after the original event. In each case consume
the whole first batch without starting a continuation and finish
at the corresponding post-batch token.

[Cases 17 and 18](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md#L231-L236)
start with `startAfter` and an insert filter. In two
[live histories](mongo80/stream_expired.py) use `killCursors` to
retire a server cursor while retaining the C stream handle.
Match the next failed `getMore` to its started request and
require `CursorNotFound` (43). Require one replacement aggregate
with the previous filter and zero batch size. Before delivery
its change stage must carry only `startAfter`. After a result it
must carry only `resumeAfter`. In each case compare the actual
value with the last cached token. Check the queued insert,
replacement cursor, status, new position, cleanup and final rows.
An optional cleanup attempt for the old cursor receives no credit
as a test of a failing cleanup command.

The [change log](mongo80/streams.py) on one voting member records each
committed data change. It excludes rejected inserts and unmatched deletes.
Open a collection stream with [the first pipeline stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/changeStream/)
and a zero initial batch. A continuation requests one event. Only a
successful empty batch with the same cursor, namespace and a valid
post-batch token can trigger another wait. A 30-second harness deadline
bounds the wait. When checking for absence of changes, require an empty
batch directly. Close every live cursor and check final collection data.

Require [event](https://www.mongodb.com/docs/v8.0/reference/change-events/)
identity, wall time, logical time, namespace, key and operation-specific
fields. The [change stream specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L88-L97)
allows a delta or a replacement for a field update. Check exactly one
complete form. For updateLookup on a delta, evaluate the document against
the majority state at lookup, including null after deletion. These cases
use top-level scalar changes without sharding or concurrent writers.

An [image watch](mongo80/stream_images.py) records the collection's
capture setting at each write. When enabled, inspect the setting in
listCollections. A subsequent collMod cannot provide a missing image
retroactively. Under [whenAvailable](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/changeStream/)
require the exact point-in-time image or explicit null on an applicable
change. Inserts have no pre-image. Deletes have no post-image. A
replacement always provides its new value. Schedule two updates, a
replacement and a deletion before reading the first event. A required
pre-image missing at delete time fails delivery. Account for the
cursor during cleanup, allowing the error itself to close it. These
short histories exclude expiration and truncation of retained history.

### Numbered change stream prose tests

The [topology index](inventory/stream_prose.jsonl) follows all
[19 entries](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md#L163-L248).
The extractor checks source order, explicit removals, the topology
exception and C functions with their registrations. Test 19 uses the
published large-event scenario with the public C API. The pinned
[C file](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-change-stream.c)
has no corresponding numbered registration. Shared registrations
and histories count once. A link describes a check and confers
no passing verdict by itself.

| Entries | Required observations |
|---|---|
| 1, 7, 11, 13 | Keep a live cursor after an empty opening. Expose each intermediate event identifier and the last post-batch position. |
| 2 | Project away the token. Check server error 280, its non-resumable label, the previous position and absence of a retry. |
| 3, 17, 18 | Kill the cursor and require error 43. Preserve the session, pipeline and options. Use startAfter before delivery, then resumeAfter. |
| 4, 8 | Disable retryable reads. An aggregate failure is terminal. A failed kill during resume permits the new aggregate. Match each start and completion by request ID. |
| 6 | Check the actual member role on a three-member replica set. Through mongos require the original nearest preference on both aggregates. |
| 14 | For a nonempty first batch, check the getter before iteration for two token options and an inclusive time. Exclude mongos as specified. |
| 19 | With pre-images enabled, update a ten MiB value. Require two ordered fragments with distinct ordinal fields. |
| 5, 9, 10, 12, 15, 16 | Removed upstream. No executable or passing credit. |

The ordinary selection uses 17 client histories and three deployment
setups. A router can return clean empty batches while a queued event
is pending. Within the fixture's 64-call window, each such batch must
carry the same live cursor and a post-batch token matching the getter
byte for byte. Check the following continuation and still require
delivery. The call limit belongs to the test fixture.

Each control selection adds three programs to a private deployment.
The router controls use one endpoint of the test pair, so both
control commands and the application share a router. The successful
resume on that quiescent cursor returns an empty batch with no error.
On the replica it returns the queued insert. The links distinguish
these controlled scenarios from the unified test inventory.

```sh
for suite in stream-prose stream-recovery stream-router-faults
do
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline --suite "$suite"
done
```

### Published watch programs

The [runner examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-change-streams.json)
create three empty collections in two databases before opening
the watch. A second C client writes all three documents. For the
cluster stream preserve write order across namespaces, including
the two collections with the same name. For consecutive resumes
use one collection, a batch size of one and two dropped getMore
requests. Audit the three aggregate starts and their resume positions.
The runner ignores getMore and killCursors in its event group. The
[underlying model](mongo80/runner_watches.py) also checks the
continuation sequence, generated IDs and final contents.

Bind the collection and session privately. Start with an empty
collection. Use the [published C driver inputs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams.json)
to open a watch, record its creation status, then deliver the matching
insert if the program contains one. For these collection delivery
programs request a one-event batch and a bounded await time.
Preserve the requested string or
document comment on both aggregate and getMore. Require the cursor ID
and session bound by the opening command. Check the cached resume token
and close a live cursor even when the published observer ignores cleanup.

Apply [projection rules](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/project/)
to the insert event before the C application receives it. The default
identifier remains a nonempty token. Projected operation names, new
fields and one level of namespace fields can be arbitrary strings.
The driver must return them unchanged. An unprojected event has a
logical cluster timestamp and a wall-clock BSON date. The audit checks
the published field constraints separately from the predicted result.

When auditing these watch programs, use the [unified value matching rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#matching-values).
The root command or result can have additional fields. A nested
document must have exactly the published keys unless a special matcher
specifies otherwise. For example, an expected empty cursor document
requires an empty cursor document. An optional event suffix affects
the event list only.

The [published failure cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams-errors.json)
distinguish construction from iteration. Opening a watch on a standalone
server still issues aggregate. Require code 40573. An unsupported stage
on a replica member requires 40324. In both cases the helper returns a
handle. Its error accessor exposes the server rejection. There is no
cursor to close and no automatic retry of the stream.

Removing the [event identifier](https://www.mongodb.com/docs/v8.0/changeStreams/#modify-change-stream-output)
in a projection opens the watch and fails on the first matching event.
Require a false next result, no delivered document, server error 280
and the non-resumable label. Keep the previous token available to the
caller. Close the cursor without issuing a new aggregate.

#### Watch scope and an independent writer

Use two clients against the same private deployment. Attach the stream
to the first and issue changes from the second. Map the published
database and collection names consistently. Include a second collection
in the watched database and a same-named collection in another database.
Bind each ObjectId generated by the writer to its command, insert result,
change document key, full document and final collection contents.

For the [three watch scopes](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#collectionwatch)
select events in commit order. A collection watch requires both database
and collection identity. A database watch matches either collection in
that database. A cluster watch starts on admin with
`allChangesForCluster` and receives all three changes. Apply any
published equality filter before delivery. Read back every written
collection independently, including documents excluded by the filter.

Open these watches with the published empty cursor document. The first
delivery requires at least one getMore. A later event can be buffered.
Keep every observed continuation and check the original session,
cursor and returned namespace. Bound the adapter to 64 calls per
delivery with a 250 ms await time. A missing expected event fails the
program. The limit belongs to the harness.

#### Resuming after a continuation fault

Use the [8.0 resumption rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#resumable-error)
at the failed getMore. A network loss, CursorNotFound (43) or a server
reply carrying `ResumableChangeStreamError` permits a resume. For
example, labeled code 6 resumes and unlabeled code 6 stops. Other
unlabeled codes in this profile, including 216, stop iteration. Return
the original code through the error accessor and keep the cached token.

In the resumable case, allow a kill of the previous cursor. Require
one new aggregate with the same session, scope, cursor options and
the cached token as `resumeAfter`. Bind the returned cursor ID. If
the event is buffered the application can receive it immediately.
Otherwise require one getMore on that cursor for each empty batch.
Require exactly the pending insert with the generated ID. The new
post-batch token must be available to the application after delivery.

The pinned [label cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams-resume-errorLabels.json)
include a server interruption after cursor checkout. The relay models
the corresponding labeled response before dispatch. The
[server check](#published-server-faults) exercises the real control,
label and recovery path. Disposal of the failed cursor requires
separate evidence. The program for StaleShardVersion
whose version gate excludes 8.0 remains outside this suite.

### Image expiry

The [image expiry history](mongo80/expiry.py) sets a positive four-second
lifetime, records one delete and reads its exact pre-image. Bind the
token, logical time and UTC wall time. Require one document in
`config.system.preimages` via [collStats](https://www.mongodb.com/docs/v8.0/reference/command/collStats/).
Observe the collection until that count reaches zero. Only one image
may be pending. On completion require the server clock to be at least
four seconds past the delete event's wall time. This checks the
observation times and cannot establish the exact instant of deletion.

Open another stream from the original operation time. Require the
same delete with the same token, logical time, wall time and key.
The pre-image is now null with `whenAvailable`. Require an error
with `required`. On the isolated voter check the configured seconds,
one deleted document, positive deleted bytes and completed passes
in [serverStatus](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#changestreampreimages).
Reset the setting to `"off"` and verify it. Storage pressure, oplog
truncation, transaction images and simultaneous cleanup on multiple
members remain open.

For the [published C driver image cases](mongo80/stream_image_client.py),
select each option separately on each capture setting. Only the exact
published addition of field x to the identifier-only document requires
an update event with a delta. A missing required pre- or post-image
returns false from next, leaves the previous resume token intact and
exposes the server failure through the error accessor.

A [resume position](https://www.mongodb.com/docs/v8.0/changeStreams/#resume-a-change-stream)
is local to this history and pipeline. Treat token bodies as opaque
documents. Both resumeAfter and startAfter skip the named event. An
empty batch token acknowledges the scanned position. A start time
includes the event at that time and preserves its identity. Reject
pairwise combinations of starting points.

The [C stream client](mongo80/stream_client.py) opens a collection
watch, retains its implicit session and uses a one-event batch. The
command-succeeded callback observes the cursor ID, batch length and
post-batch token before the C driver processes that reply. Compare
the public [cached token](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-change-stream.c#L552-L558)
with the token for that completed batch. An empty iteration returns
false and leaves the error accessor clear. A failed watch exposes
the server error through the accessor. The public destructor closes
the live cursor in the successful case.

For [resumption after network loss](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L726-L758)
request zero initial rows. After the first successful getMore reply
is lost, require one new aggregate with the last cached batch token
and the same session. Allow cleanup only for the old cursor. The new
cursor's continuation must deliver the missed event with the original
identity and timestamp. The next wait must return no duplicates.

The [published watch programs](mongo80/watch_resume.py) also exercise
pre-dispatch errors on a private relay. On 8.0, a network failure, a
CursorNotFound error or a resumable error label warrants one resume.
After each [successful reopening](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L760-L775),
the next interrupted continuation can resume again, including after
an empty batch. For the two-loss schedule, partition the observations
both by public iteration and by successful batch. Each iteration with
a limit of one ends with one document and its cached position. The
first two batch replies identify the reopened cursors. Bind each
position before checking the next request. Verify the three deliveries
against the independent writer's generated identifiers and insert order.
Server failpoint timing and generation of error labels remain separate
obligations.

For the [document change examples](mongo80/watch_changes.py), derive
the event from the old document and the requested operation. Preserve
the generated identity through updates, replacements and deletion.
Resolve an [ambiguous path](https://www.mongodb.com/docs/v8.0/reference/change-events/update/)
in the original containers. An array index is an int32. A numeric
document key stays a string even when preceded by an array index.
Constrain the complete nested update description. Check the stored
document again after consuming the stream.

The [general rule for truncation](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L274-L289)
allows either an array replacement or a reported length change.
The [published prefix example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams.json#L112-L194)
selects the latter. Its pipeline preserves the first two elements
unchanged. This narrower assertion applies to that example only.

The [catalog watch programs](mongo80/watch_catalog.py) record native
drop success or the [specific setup exception for code 26](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1216-L1225).
They use independent listCollections calls to bind identities. The
renamed handle must read the original rows. Its new namespace must
retain the source UUID. The old name must be absent. When a rename
displaces a collection, check its UUID in the expanded operation
description. The [8.0 rename event table](https://www.mongodb.com/docs/v8.0/reference/change-events/rename/)
lists collectionUUID while the [driver list of event types](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L208-L228)
omits rename. Presence on that event remains open. Enforce the
original identity whenever supplied.

After a drop or rename of the watched collection, require a terminal
[invalidate event](https://www.mongodb.com/docs/v8.0/reference/change-events/invalidate/).
A previous call may already have buffered it. Keep every cursor reply,
require the final ID to be zero, and account for every returned row.
The next public iteration must yield neither an event nor an error.
Check the same closure after a published prefix ending at rename, as a
separate probe. Database watches remain live after collection creation.
Expanded creation of a view omits the collection UUID.

The [published sharding case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams-showExpandedEvents.json#L461-L514)
requires a router. Create an empty collection, open its expanded watch,
then issue shardCollection on admin with the ascending _id key. Bind the
collection UUID from listCollections and check the
[event fields](https://www.mongodb.com/docs/v8.0/reference/change-events/shardCollection/)
against the command and the post-command catalog. The uniqueness option
is false by default. A range key has no hashed zone pre-splitting.
This expanded-event schedule uses a single config shard. The [routed
key cases](mongo80/stream_sharding.py) exercise ordinary events on two
shards and a second router. Concurrent writes during migration remain open.

For a [database or deployment watch](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L629-L667)
use the collectionless aggregate argument 1. The deployment watch
runs on admin with `allChangesForCluster`. Require a cursor namespace
under the requested database. Derive the getMore and killCursors
collection from that namespace, preserving dots in the suffix. Check
membership with writes to three collections in two user databases.
The database and client watch helpers must use that same suffix and
their opening command's session for getMore and cursor destruction.

The [catalog transition](mongo80/stream_catalog.py) reports a drop
or rename before invalidating a collection watch. Dropping the
one-collection database emits its collection drop, its database drop
then [invalidation](https://www.mongodb.com/docs/v8.0/reference/change-events/invalidate/).
Require closure. A drop's invalidate token fails with resumeAfter.
With startAfter on a new stream, see the recreated collection.

The [restart cases](mongo80/stream_restart.py) watch the original
collection name across a rename, collection drop or database drop.
Require one old insert, the catalog change and a final invalidate
event. With a following insert-only match, both catalog events are
hidden. Require the [last empty batch](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/change_streams/start_after_invalidation_exception.js)
to close the cursor and yield an opaque resume position. Intermediate
empty batches must retain the old live id. Continuing that id after
the terminal batch must fail with code 43.

Check `resumeAfter` rejection and [startAfter](https://www.mongodb.com/docs/v8.0/changeStreams/#startafter-for-change-streams)
success with the same pipeline and token. Recreate the watched name
before or after the new watch. Reuse the document key with distinct
data. Require the first new insert exactly once, excluding the old
insert and any activity on the renamed collection. When a second
[create and drop](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/change_stream_sharded_startafter_invalidate.js)
precedes the restart, require that drop and a distinct terminal token
before advancing to the third generation.

The [routed restart cases](mongo80/routed_restart.py) start a collection
watch through mongos before the namespace exists. On one config shard
observe two empty generations or select only the first invalidate event.
The [filtered release example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/change_stream_sharded_startafter_invalidate.js#L17-L43)
starts a fresh unfiltered watch after that event. Keep this exception
local to the example. The [manual](https://www.mongodb.com/docs/v8.0/changeStreams/#resume-a-change-stream)
warns against changing options or pipelines when resuming. Require an
empty batch, a live empty poll, the new insert and another empty poll.
The router permits periodic no-ops in these cases, so the initial
post-batch token may advance beyond the supplied position.

On [two shards](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/change_streams.js#L198-L267)
use an ascending `_id` or a second indexed field with distinct values.
Seed both ranges before the watch. Commit one more insert on each
owner. Deliver the lower insert, drop the collection, then deliver
the upper insert, drop and invalidate in order. With the same FCV and
watch options, resume after the lower insert. Require the same last
three event tokens and cluster times, preserving the original
[document key](https://www.mongodb.com/docs/v8.0/reference/change-events/insert/)
even after removal of the collection. Check this with default collation
and with explicit simple collation. In both runs the old cursor must
be unusable after its terminal batch.

Check both the event and the end of the cursor. With a batch size of
one, follow the [release helper](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/libs/change_stream_util.js#L435-L445)
and require a separate empty closing batch with id zero after the
invalidate event. A [batch size](https://www.mongodb.com/docs/v8.0/reference/command/getMore/)
of two leaves space for the end of the cursor in the same response.
In that case accept either zero or the original id and correlate it
with the next read of the old id. Zero requires error 43. The original
id requires the empty closing batch. No further event is legal.
In both cases repeat the old request and require error 43.

### Change streams across a shard key transition

Use the [collection and database cases](mongo80/stream_sharding.py)
to watch a collection before it has a shard key. Give its documents
an indexed field `x`. A second collection has the same identifiers but
uses `y`. Match the watched collection by `ns.coll` in the pipeline,
including on resume. Keep the balancer stopped. Observe only committed
writes in a known order. A sibling event must never stand in for a
watched event or appear in the final empty batch.

The [first event](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/change_streams_unsharded_becomes_sharded.js#L32-L87)
has only `_id` in its document key. Shard both collections without
closing the cursor. Split each at ten. Subsequent keys contain exactly
`x` and `_id`, including after the upper range moves to the other
owner. Their field order is unspecified. Resume after the first token
or at its timestamp. Only the
timestamp includes that event. On replay keep the original key shape,
opaque token and cluster time. Read both collections in order through
the router. Check each member separately against the half-open ranges
of the corresponding field.

For [updates across both owners](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/change_streams/resume_change_stream.js#L47-L85)
move a populated range before opening the watch. Update one row on each
owner. Close the watch, then insert on both sides, including the exact
boundary. Replay from the first update. Require the same original
positions and the two new inserts. Compare the updated fields of a
delta or the entire replacement. Neither may change the routing key.

On [two routers](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/change_streams/resume_change_stream_from_stale_mongos.js#L23-L80)
use a fresh cluster for each case. Either read through the second router
before sharding or leave it unused for this namespace. This controls
prior access without assuming that metadata remains cached. Capture an
event token from the new owner on the first router, write two further
inserts and close the first cursor without reading them. Open a new
cursor through the second router with that token. Both inserts must
arrive once in order. Close this new cursor on the same router.

### Cross-database change events

A [cross-database rename](mongo80/cross_rename.py) on a replica set
has a different event sequence. Open separate expanded watches on
both sides at the same scope after the setup writes. Use an unused
destination name, replace a populated destination, or request the
rename without replacement permission. In the last case require both
catalog entries, UUIDs, contents and indexes to survive. A majority
insert on each name must be the next event on that side.

For a successful [copy and drop](https://www.mongodb.com/docs/v8.0/reference/command/renameCollection/)
require the source to disappear. Inspect the final namespace, its
three documents and its indexes. The new UUID must differ from the
source and any old target. Follow the release's
[expanded event order](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/change_streams/ddl_rename_cross_db.js).

| Watch | Required observations, in order |
|---|---|
| Source database | Drop with the original identity, then live and empty |
| Source collection | Drop, then invalidate and close |
| Destination database | Temporary creation, both index builds, three inserts, rename, insert on the final name |
| Destination collection | Rename into the watched name, then invalidate and close |

Bind one temporary collection named `tmp`, five ASCII letters or digits
and the suffix `.renameCollection`. Require the same name through
the final rename. Its expanded description must name the target
and identify the removed UUID only when replacing a collection.
Keep the rename event's own UUID conditional as in the C driver
catalog watch. Check the final UUID on the temporary creation,
index builds, inserted documents and subsequent marker.

On an [expanded database watch](mongo80/stream_expanded.py), bind
the named collection's immutable UUID from a full listCollections
entry. Require this UUID on create, createIndexes, modify, dropIndexes
and drop. Check index definitions and both sides of each visibility
change. A second creation with the same name gets a fresh identity.
With expansion false or omitted, only the two drop events survive
this schedule. The database cursor remains live.

The [8.0 create entry](https://www.mongodb.com/docs/v8.0/reference/change-events/create/)
dates nsType to 8.0.5. The [driver type definition](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L122-L130)
and its test use 8.1. For this family-wide 8.0 contract check the value
collection if present. A patch-specific presence requirement stays open.

The [transaction stream](mongo80/stream_transaction.py) interleaves
an independent collection watch with two inserts in a transaction.
The visible log stays unchanged between statements and after an abort.
A majority commit appends both entries with their [transaction
metadata](https://www.mongodb.com/docs/v8.0/changeStreams/#change-streams-and-transactions).
Require the session id and exact transaction number on each event. Use
the first token to resume at the second event, even if both events
have the same logical time. Reusing aborted keys must expose only the
subsequent committed events.

### Large event boundaries

The [fragment model](mongo80/stream_split.py) permits a single final
`$changeStreamSplitLargeEvent` after the change-stream stage. The
[manual and driver examples](inventory/split_events.jsonl) fix two
payload lengths and fragment sequences. An unsplit event has no
`splitEvent`. For n fragments, require indexes 1 through n and total
n on each document. Bind distinct opaque resume tokens. Each fragment
must preserve whole top-level fields. The manual update places context
and post-image first, pre-image second and the update description last.

To check resumption, project three fields of 5, 5 and 12 MiB while
preserving the event token. Only the first two can fit together.
Thus maximizing the number of fields requires both in the first
fragment. Resume after it and require the third field alone. Resume
after that final fragment and require the next insert, then an empty
live batch. A single projected 20 MiB field cannot be divided. Without
the split stage an oversized event requires BSONObjectTooLarge.

## Causal consistency

The [causal model](mongo80/causal.py) tracks operation and cluster time
in a majority session on one voting member. Treat them as separate BSON
timestamps. Bind both on acknowledged replies, including per-item errors.
Each subsequent majority read includes its level and the preceding
operation time as `afterClusterTime`. Require [read-your-writes and
monotonic reads](https://www.mongodb.com/docs/v8.0/core/read-isolation-consistency-recency/#causal-consistency-guarantees).
For writes the [concern specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/read-write-concern/read-write-concern.md#L106-L124)
allows a read concern containing only that time bound. The
[C driver tests](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/causal_consistency/causal-consistency-write-commands.json#L1-L12)
include replica sets. The raw histories exercise insert, update, delete
and findAndModify independently with subsequent data checks.
Separate histories exercise the same bound for bulkWrite, create,
createIndexes, drop, dropIndexes and dropDatabase. Each includes a
prior read, the write and a check of the affected data or catalog.
The C client also checks the public bulk command with an explicit
session. The [C test runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L135-L139)
skips the optional dropIndexes helper. Its wire obligation comes from
the read concern specification.

The [C client](mongo80/causal_client.py) checks explicit session defaults,
opt-out, concern merging and getMore. Observe the two fields in the
command-succeeded callbacks and check the getters against the final
clock of each call. A subsequent command must gossip a cluster time
at least as recent as the session's prior value. Local advances take
the larger unsigned pair, comparing seconds before increments.
Synthetic times exercise local calls only.

### Published causal writes

The [18 programs](mongo80/causal_programs.py) use an explicit session
on one voting member with retries disabled. The first operation has
no causal time or read concern, including the example starting with an
insert. Bind the logical session id from the getter. Observe each
command's operation time and cluster time in its succeeded callback.
Every following write carries the same id and the immediately preceding
operation time without a level. A collection bulk advances this rule
between its insert, update and delete. The
[client bulk example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/causal_consistency/causal-consistency-clientBulkWrite.json)
checks one `bulkWrite` on the admin database. After each call, require
the session getters to expose the final observed clocks.

Apply the [C allowlist](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L1519-L1550)
to the catalog helpers too. Create the temporary collection or
database before the setup drop, keeping both inside the private
deployment. For the optional plural drop-index example, use the
[singular helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L867-L891)
with the documented wildcard after building a secondary index.
The C call supplies command coverage only. Separately exercise the
plural drop helper after the published find on the same causal
session. Bind both command events to one session ID, require success
and verify removal of the seeded index. Generic run-command
APIs follow separate [causal concern rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/causal-consistency/causal-consistency.md#L252-L267).

The pinned [get_cluster_time return description](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_session_get_cluster_time.rst#L21-L24)
inverts the empty case. The [sessions specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/driver-sessions.md#L243-L247),
[getter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L837-L848)
and [bundled test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-client-session.c#L874-L877)
all require NULL on a fresh session. Use that reading.

## Snapshot sessions

The [snapshot model](mongo80/snapshot.py) keeps a map from times to frozen
document states for a single unsharded collection. On a single voter,
complete each majority write before selecting another view. Without
`atClusterTime`, read the latest majority-committed view and bind the
returned [snapshot timestamp](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/).
For find and aggregate this field is inside the cursor. For distinct it
is at the top level. For a retained time T, evaluate the operation on
the saved state at T, independent of the session making the request.
Leave the current data and other views unchanged. An ordinary read
checks the latest writes. Reject conflicting time bounds and snapshot
read concern on count. The histories assume a short run within the
retention window and exclude future times and elections.

The [C session](mongo80/snapshot_client.py) begins without a timestamp.
After the first read the [getter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L859-L883)
reports an immutable time. Require that time on subsequent snapshot
reads and omit read concern from getMore. The saved view survives an
insert, update and delete by implicit sessions. A transaction attempt
fails locally. The getter also reports a local error for ordinary sessions.

### Published snapshot reads

The [programs](mongo80/snapshot_programs.py) translate the 13
[C driver examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/sessions/unified/snapshot-sessions.json).
The input inventory contains initial documents and operation arguments.
The rule for each read is a transition on current data D and an optional
pair (T, V) per explicit session.

1. With an empty pair, copy D into V and issue the read with level
   `snapshot`. Bind T from the command success callback at the required
   field path. Verify that the getter returns T.
2. With a pair, send T in `readConcern.atClusterTime` and read V. A
   count uses an aggregation. Distinct returns the unique projected
   values. An implicit read omits the concern and reads D.
3. An intervening majority write changes D. Keep every (T, V) pair
   unchanged. Each of two active sessions can select a different V.
4. On a saved-time operation, keep the BSON seconds and increment.
   [Initialize](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_session_opts_set_snapshot_time.rst)
   the other session with the saved time. Its first getter and first
   command must use T, even after another majority write. Only the
   matching saved view can supply its results.

All started events within the published observation window undergo the
source filters. The isolated seed and final sorted read stay outside it.
The eight multi-value distinct or unsorted find assertions have multiset
checks. For the [published array matcher](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L2626-L2632),
also check equal lengths and the value at each position. Generate
this sequence in input order, keeping only the first occurrence
of each distinct value. Verify that sequence against the pinned
examples at extraction. Record [both verdicts](README.md#exact-published-examples)
without sorting any observation. A different legal permutation
requires review of the example. The API imposes no order on
these reads. No clock value comes from a different run.

### Snapshot rejections

The [rejection model](mongo80/snapshot_errors.py) separates
[standalone reads](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/sessions/unified/snapshot-sessions-not-supported-server-error.json)
from [writes and catalog requests](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/sessions/unified/snapshot-sessions-unsupported-ops.json)
on a single voter. For the first operation in the snapshot session,
require the session identifier and `readConcern: {level: "snapshot"}`.
The [session specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/snapshot-sessions.md#L236-L242)
requires dispatch even for commands that do not accept this concern.

The started callback precedes a failed callback for the same request.
Bind the positive server error code from the failed reply and require it
in the callback error and the public helper error. A local validation
failure cannot satisfy these observations. The operation must leave the
seed data intact, as verified by a sorted read after session destruction.
The published cases leave the exact error number unconstrained.

## Transaction visibility

The [transaction transition](mongo80/transactions.py) maintains committed
collections and at most one pending transaction per session. Allocate
an increasing int64 transaction number for each start. Take the private
snapshot at the first statement. Only this request includes
`startTransaction` and any transaction-level read concern. The session,
number and `autocommit: false` remain fixed for every statement and
cursor batch. Use a majority write concern on the terminal request.

Each statement reads its private collection and updates the private
state. [Commit](https://www.mongodb.com/docs/v8.0/reference/command/commitTransaction/)
publishes every written collection together. [Abort](https://www.mongodb.com/docs/v8.0/reference/command/abortTransaction/)
discards all changes. Outside reads use committed state. An overlapping
read-only transaction retains its earlier snapshot, as exercised by the
[C driver isolation examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/legacy/isolation.json#L122-L213).
Ending an older read-only transaction cannot undo a newer commit.
Restrict ordinary statements to existing collections and drained cursors.
Track a separate version per collection. Two concurrent writers in
disjoint collections can use the same integer id and commit in either
order. Each commit publishes only the collections written by its owner.

The negative histories exercise a [competing insert](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/legacy/errors.json#L108-L165)
and an [update on a stale snapshot](https://www.mongodb.com/docs/v8.0/core/transactions-production-consideration/#in-progress-transactions-and-write-conflicts).
The losing statement fails with WriteConflict (112) and its transaction
can no longer publish writes. Attempted commit fails with NoSuchTransaction
(251). Require the transient transaction label on both failures and
forbid commit uncertainty. Other string labels are unconstrained.

The [C transaction model](mongo80/transaction_client.py) observes five
public states. Starting and in-progress transactions are active. Only
the first statement sends the start flag. Empty commit and abort calls
complete locally. An invalid sequence leaves the state unchanged and
sends no command. The [C implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L1150-L1199)
increments the transaction number before checking for unacknowledged
write concern. A [repeated nonempty commit](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L359-L367)
retains the same number and uses majority with the original write
timeout or 10 seconds if omitted. The commit time limit is distinct
from the write timeout. The next ordinary operation resets the public
state. Automatic retry under transport failure remains open.

### First statements and catalog visibility

The [three transaction examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-transactions.json)
distinguish local validation from dispatch. A replacement document
passed to updateOne fails in the C client. Require no command event,
state STARTING, and a local abort with no server work.

The [catalog programs](mongo80/runner_transactions.py) use the
[single-participant creation rules](https://www.mongodb.com/docs/v8.0/core/transactions-operations/#explicit-create-operations)
with the default local transaction read concern. Remove a preexisting
empty collection. Start a transaction and either recreate that
collection or create a named index on the absent collection. Observe
the start flag on that command alone. On a separate client require
absence before commit and availability afterward. For the index,
require both the primary and secondary definitions. In two additional
abort controls, require absence after the transaction ends.

The [wire model](mongo80/transaction_catalog.py) extends this to a
single writable member with a fresh database for each history.
Let C be the committed collection at transaction start and P its
private copy. Carry read concern on the first statement only.
Use the following [creation rules](https://www.mongodb.com/docs/v8.0/core/transactions-operations/#administration-operations)
for plain collections and named ascending indexes.

| Operation | Preconditions in this domain | Permitted effect |
|---|---|---|
| Explicit create | Local read concern, P absent | Create P |
| Explicit create on an existing namespace | Local read concern | Abort with NamespaceExists |
| New index | Local read concern, C absent, P absent or empty | Create P if needed, add the requested definitions |
| Identical index | Local read concern, every definition present in P | Succeed without changing P |
| Insert or upsert into a missing collection | Local, majority or snapshot | Implicitly create P with the written row |
| List collections or indexes inside the transaction | None | Reject |

An [existence check](https://www.mongodb.com/docs/v8.0/core/transactions/#operations-supported-in-transactions)
can succeed on a populated collection. A mixture of old and new
definitions still requests creation. Reject an additional index
on an empty pre-existing collection and on a populated new one.
Check the reported index count after a successful operation and
the initial count for a previously present collection. If supplied,
the [automatic creation field](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#output)
must be a boolean. When the collection was created earlier in the same
transaction, check the statement-level attribution of false separately.
Listing after commit verifies the actual set independently.

The [release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/txns/create_collection.js#L83-L98)
requires NamespaceExists (48) on transactional creation of an existing
collection. Check that any prior staged writes disappear and that
subsequent commit and abort on separate sessions both fail with
NoSuchTransaction (251). Check the general [identical options rule](https://www.mongodb.com/docs/v8.0/reference/command/create/)
on the same creation reply as a separate public requirement.

Commit publishes P and abort discards P. After a rejected statement,
explicitly abort and accept either acknowledgment or NoSuchTransaction
if the server already [ended the transaction](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L813-L816).
Require C to remain unchanged in both cases. Outside the session,
observe the committed namespace, any indexes and sorted rows before
and after completion. This scope excludes cross-shard creation and
does not prescribe a lock strategy.

### Published commit sequences

The [commit model](mongo80/commit_programs.py) reads the ten
[published sequences](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/unified/commit.json).
It queries both public state getters after each operation. Empty
attempts advance the transaction number without a terminal command.
Invalid terminal calls preserve the state and have no command events.
An ordinary write after completion clears the state. The variants
with retries disabled check the absence of transaction control fields.
For a later first statement or the ordinary write, bind the previous
terminal operation time and require it as the causal bound.

With one voter, a commit requesting ten acknowledgements applies the
insert but cannot meet the write concern. Require a failed C call,
code 100 in the write concern error, committed session state and
the inserted document in an independent read. The [transaction rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L768-L775)
exclude the unknown-result label for an impossible acknowledgement.
The published test also excludes the transient transaction label.

### Bulk and retryable writes on the same session

The [transaction write model](mongo80/transaction_writes.py) uses the
three [client bulk schedules](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/unified/client-bulkWrite.json)
and the first [retryable insert schedule](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/unified/retryable-writes.json).
Seed documents on a separate session. The bulk starts the transaction
on the wire. Translate its single published namespace, run the ordered
models in sequence and retain each original operation index. For the
verbose case require all individual results and five summary counts.
For a client with majority write concern and a transaction set to one
acknowledgement, omit the statement write concern and apply the override
to commit. Supplying write concern directly on the bulk fails locally,
leaves the session starting and permits an empty abort.

An explicit session shares its transaction number counter with retryable
inserts. The first transaction commits at 1, the next ordinary insert
uses 2, the next transaction aborts at 3 and the final batch uses 4.
Only the transaction statements carry transaction control flags. Abort
discards the uncommitted insert while retaining the counter and causal
time. Verify visible documents after closing the session.

### Interrupted first statements

The [fault schedules](mongo80/transaction_faults.py) enable both retry
options. After receiving the first transaction insert or find, a private
loopback relay closes that connection without sending the statement
upstream. Require evidence of the intercepted request, exactly one start
event for that statement and a failed C call with a socket error. Check
`TransientTransactionError` on the insert reply or cursor error document.
A write inside the transaction cannot add `RetryableWriteError` here.
Use [mongoc_error_has_label](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_error_has_label.rst)
on a copy of that same error document. Require an exact positive lookup,
reject a prefix and a lowercase spelling, then repeat the positive lookup.
For the failed insert also reject the retryable write and unknown commit
labels. Each lookup is local and must emit no command. Release the copy
before the next unrelated call.
The read case ends its published observation window before abort. Both
schedules then check abort on the original session and empty readback.

Use the [session dirtiness rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/driver-sessions.md#L670-L676)
before the fault, after the failure and after abort. Destroy the session
and require a fresh identity for the next implicit read. This models the
client-visible close. The server operation to install a failpoint remains
partial. A lost reply *after* dispatch is a separate fault.

## Retryable writes

On the replica profile, the [retry transition](mongo80/retry.py) assigns
a positive int64 transaction number per session. The first successful
write computes a new state and a result predicate. Retain that predicate
with its session and number. An identical retry before expiry uses the
same predicate and leaves data unchanged. This includes a prior image
returned by findAndModify. Neither request depends on a previous reply.
The [retryable writes test plan](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/retryable-writes.md#L509-L518)
distinguishes stable results from at-most-once effects.

For [serverStatus transaction counters](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/#mongodb-serverstatus-serverstatus.transactions.retriedCommandsCount)
bind each initial int64 once. Check exact changes relative to that base
within this history. Retrying a batch of N successful inserts adds one
retried command and N retried statements. Only the first execution
contributes a transaction-table write. Use a dedicated deployment with
no other client traffic or migrations.

The [retrying C client](mongo80/retry_client.py) enables retryable writes
on a fresh explicit session. For eligible writes require the next
int64 transaction number. Multi-row updates and deletes omit that number.
A [loopback test connection](../../../tests/mongodb/contract/loss.py)
can withhold one complete reply to a predetermined command and disconnect.
The emitted predicate for that reply independently requires success
and the expected counts. The driver must emit two command events
with the same session and number, produce the correct public result and
leave exactly one data effect. No captured bytes are saved or sent again.

### Published writes with implicit sessions

The [C driver inputs](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_writes/unified)
define the setup documents, method, options and interruption schedule.
The [write model](mongo80/retry_writes.py) computes the state and public
return value before the extractor audits result, event and outcome assertions.
Bind the first attempt's UUID and positive BSON int64 number. Require both
again on its sole retry. A setup insert can consume a transaction number
and must complete before interruption becomes possible.

Use the [published interruption semantics](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/tests/README.md#L14-L39)
for a replica set without a client operation timeout. Let a valid operation
on state S yield state T and response R. A disconnect before dispatch leaves S.
One such loss followed by success yields T and R. Two such losses leave S,
produce a labeled network error and exhaust the retry budget. A disconnect
after receipt of R leaves T. Check R privately, then require the retry to
produce the original result and leave T. Check the entire collection in
identifier order. For sorted removals, require unique integral sort keys in
the matching set. For the increment upsert, include both integer equalities
in the base document. Check the inserted identifier in both responses.

Multi-document updates and deletes, output pipelines and unacknowledged
inserts omit the transaction number. The unacknowledged insert also omits
the session. Its subsequent ordered read checks the effect. The loopback
relay observes command boundaries only. Server failpoint configuration
and internal commit timing remain partial in the assertion inventory.

### Collection groups and labeled failures

The [batch transition](mongo80/retry_batches.py) partitions a small
collection bulk at each change of command type. Eligibility is a property
of each resulting group. A multi update or multi delete excludes its
group. Assign a positive int64 to each eligible group and increment it
once if that same session has already issued an eligible command in the
bulk. A retry repeats the group's original identity. A subsequent group
may acquire a different implicit session. See the
[numbering rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/retryable-writes.md#L252-L273)
and [dirty session lifetime](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/driver-sessions.md#L672-L676).

After each logical group, retain its abstract response, cumulative counts,
upsert indices in original request coordinates and resulting documents.
Two pre-dispatch disconnects in an ordered group require a failed execute,
the preceding prefix's counts and documents, and no later commands.
For loss inside a multi-statement group check the client-visible retry
with a withheld group reply. The exact statement where the server was
interrupted is outside this model.

A labeled acknowledgment error preserves a private successful response
and adds a write concern error plus a top-level retry label. The retry
must succeed without duplicate effects. Two labeled no-write errors are
delivered before dispatch. Check both labels, code 64, stable generated
identifier and an empty namespace. These equal errors do not distinguish
which response took precedence. Only the input vector may select a fault.

### Client bulk command

For one ordered [client bulk](mongo80/retry_client_bulk.py), compile all
models into a single command against admin. A multi-document operation
anywhere excludes the entire command from retry. Disabling retries on the
owning client also omits the transaction number. Neither path repeats
a labeled failure. An eligible retry reuses its original session, number,
operation sequence and namespace table.

Check [the exception channels](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L820-L847)
separately. A lost request or command error without a successful attempt
leaves the collection unchanged and returns a top-level exception with
no result. Check the stream category for a client disconnect, the server
code for a rejected command, and the required label in the C exception
reply. A labeled write concern error after success preserves the effect.
When ineligible, expose the affected counts alongside a write concern
exception. When eligible, retry once and check verbose per-index maps,
the original result cursor and the final collection.

## Routed transaction ownership

On the private config shard use the [transaction pinning and recovery rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#mongos-pinning).
Start with an unpinned session. Beginning a transaction is local. Bind a
positive server ID at the first statement. Each request and completion
must have that ID through the terminal command in this no-retry domain.
The C session accessor must agree. Commit preserves the pin for a possible
second commit. Abort releases it.

For each successful statement bind an opaque `recoveryToken` document
from its reply. Replace the binding after each statement, including a read.
A read before any write still requires a document. Send the most recent
one unchanged in the completion command. Validate the final committed or
discarded state with a separate read. The wire program and public C calls
use distinct namespaces. Each token is scoped to one history. Supplying
a fixed document or a value from another history fails validation.

These single-router cases cover token exchange and local pin state.
They give no credit for choosing between multiple routers, moving a
transaction, coordinating multiple shard participants or failover.

### Two router addresses

The `two-routers` profile requires two distinct private loopback
addresses and a third address for the config member. After the first
router exposes the config shard, require the second to report a router
handshake and the same shard list. Supply only the two router addresses
as C client seeds with direct connection disabled. Either can win
selection. Apply the server ID and token constraints above for both
commit and abort, without requiring a particular selection order.

The private MongoDB deployment uses two router processes. The Mako
profile uses two listeners on one engine. The profile covers client
selection and transaction ownership on one participant. It leaves
independent router process loss and cross-shard recovery open.

### Published pin transitions

For the [published session programs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/unified/mongos-unpin.json)
request a sample of session ownership at each assertion location. Keep
the expected direction out of the input. The transaction state machine
predicts the ID. A separate source pass audits the direction and the
public C accessor against the published operation.

Starting a new transaction after commit clears the prior selection even
before the next statement. An ordinary read or write with that session
also clears it. The read has no transaction number. A retryable insert
increments the shared transaction number. Neither command carries a
transaction flag or recovery token. Bind each fresh driver-generated
ObjectId to its outgoing document and the public insert reply. After
destroying the session, require exactly the committed IDs and documents,
independent of their order. The abort path leaves an empty collection.

#### Interrupting the pinned router

The [targeted fault operation](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#targetedfailpoint)
requires a pinned session. Check the C accessor immediately before
the interrupted command. Both private addresses have a relay. Bind
the route to the first transactional insert and inject once on the same
port, session and transaction number. Reject a new first statement or a
different owner. Never use a client-supplied address to open a socket.

The error profiles specify exactly which labels the relay supplies.
For a terminal LockTimeout supply `TransientTransactionError`. For an
abort with ShutdownInProgress supply no labels. Neither profile supplies
`RetryableWriteError`. The [8.0 driver rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/retryable-writes.md#retryablewriteerror-labels)
precludes inferring that label from a server code. Require one failed
command event. A commit returns failure with the supplied code and
transient label, without an unknown commit outcome. Both failed aborts
return success to the caller. Require an unpinned session after each.

An intercepted terminal command never reached the participant. An outside
read proves visibility only. It cannot prove participant cleanup. Keep
server error labeling and failpoint administration separate from this
conditional client check. Count each targeted fault as partial.

#### Second-statement error and reselection

The [published pinning programs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/transactions/unified/mongos-pin-auto.json)
begin with two documents and a staged third insert. Generate the second
statement on an isolated copy of that state. Interrupt it before dispatch.
Require a single failed attempt with the original server, transaction
number and session. No second statement can consume a new start flag
or replace the first recovery token.

| Input on that router | Public error | Next session sample |
| --- | --- | --- |
| Interrupted without labels | Server code 11601 without a transient label | Original server ID |
| ShutdownInProgress with a transient label | Server code 91 with that label | Zero |
| Connection closed before dispatch | Stream error with a driver-added transient label | Zero |

After release, abort can select either server. Bind its request and
server IDs again. Correlate the completion even when abort suppresses
a command error. Retain the last successful transaction token. Require
the two seed documents after abort. A successful commit after Interrupted
adds only the first insert. The actual disposition of these errors on a
server implementing failpoints remains outside this relay profile.

The C driver's [unified result checker](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/result.c#L433-L454)
disables the code-name check pending CDRIVER-3147. A failed command
event preserves that field. This leaves the C result check partial.

For the [public exception](https://pymongo.readthedocs.io/en/4.20.3/api/pymongo/errors.html#pymongo.errors.OperationFailure),
use an explicit setup session with majority write concern. Advance the
two-router session to at least the setup cluster time before starting
the transaction, as required by the [unified runner](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3234-L3249).
Observe the first insert's
address and direct a single interruption to that router through a control
client. Require code 11601 and `Interrupted` from the second insert's
exception. Check that both `TransientTransactionError` and
`UnknownTransactionCommitResult` are absent on that exception.
Both inserts and commit must use the same address, session and
transaction number. Require one fault entry and read back exactly
the two seed documents and the first insert. The [runner example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-transactions-mongos-pin-auto.json#L58-L233)
and its transaction counterpart share this one execution. Validate
each source's error requirement independently. Keep the C session
accessor and targeted installation witnesses separate.

For a failed find or aggregate cursor, require zero rows and inspect the
cursor error document. For count, require the public result `-1` and
read the accompanying aggregate reply. Distinct uses a collection read
command. The published generic insert uses the database command API
with the original command body and the same explicit session. Each
operation must expose the expected label constraints through its own
error result. No successful reply is reconstructed from an event.

For a collection bulk, attach the existing session to the creation
options before queuing the one insert, update or delete. Let the
transaction control write concern. After the failed execution, check
the zero server ID, error and merged reply and destroy the bulk before
sampling ownership. For the 8.0 client bulk, set the session on the
bulk handle and require a top-level exception. Its error reply carries
the label constraints. The single dispatched command cannot produce
a partial result or item errors in this pre-dispatch fault profile.

## Client backpressure

The [driver retry policy](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-backpressure/client-backpressure.md)
and [C command loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-retryable-cmd.c)
give a separate retry budget to a command with both `RetryableError` and
`SystemOverloadedError`. The first domain uses a single directly addressed
replica member, acknowledged writes, no operation timeout and the default
two adaptive retries. Code 2 alone confers no retry eligibility here.

For each attempted command start at index `i = 0`. On a supplied failure
emit a failed completion and leave storage unchanged. Advance to `i + 1`
only if `i < 2` and the following gate is true.

| Operation | Required options |
| --- | --- |
| Reads, including ordinary aggregate | `retryReads` |
| Writes, multi writes and aggregate ending in `$out` | `retryWrites` |
| Generic database command | `retryReads` and `retryWrites` |

When the fault prefix ends, forward the next request once and apply its
ordinary postcondition. After exhaustion require an unsuccessful C call
with a server error. Check the collection contents in a separate read.
Numbered writes retain a session and transaction number over the loop.
Each start requires one completion with the same request ID and command
name. The observer copies a failed reply before the callback returns.
Check the [published event groups](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/backpressure)
after compiling the input program.

Catalog reads include the known database or collection in the returned
names or documents. Collection listings use a private database to keep
the unfiltered cursor in one batch. An index listing returns the primary
index for a newly created collection. The C driver omits the optional
`listIndexNames` helper. Its underlying listing operation checks the event
sequence. Database aggregate uses a
local session read limited to one, after creating the collection with an
implicit session.

For `getMore`, a three-document fixture assigns unique integer IDs to
the anonymous documents in input order. The first successful find binds
a live cursor, its namespace and a two-row batch. Keep that cursor and
session fixed on every continuation. A sorted success returns all three
documents once and closes with ID zero. Failure leaves an unordered prefix
of two distinct documents and requires a matching `killCursors` pair.

Index writes preserve the explicit [C test key and name](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/backpressure/backpressure-retry-loop.json#L4013-L4230).
That specimen uses `{x: 11}`. The [8.0 manual](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/)
documents direction values `1` and `-1`. The fixture requires a successful
build and the presence of `x_11` when admitted. Ordering and other
non-unit values remain unspecified. A rejected named drop retains its
prepared index. A wildcard drop uses the named helper with `"*"` in
the C program. List all names after each attempt.

The [public helper histories](mongo80/driver_helpers.py) exercise
the [Rust collection methods](https://docs.rs/mongodb/3.11.0/mongodb/sync/struct.Collection.html)
`find_one`, `list_index_names` and `drop_indexes` separately. Run
each with two transient failures, a single failure with retries
disabled and a permanent failure. Require three, one and three
attempts respectively. Correlate every completion by request ID.
Each failure requires code 2 and both overload labels. On success,
require an absent document, the sole name `_id_` or a successful
drop. On failure, require a final server error with the same code
and labels. Disable the fault, check its entry count, then verify
the original documents and primary index from a separate client.
These operations supply only the nine published helper results.
The C histories retain their own event and readback requirements.

For a single insert in a collection bulk, require the selected server ID
on success. A final rejection returns zero, leaves each count zero and
carries both error labels. The client bulk uses the 8.0 `bulkWrite`
command with one namespace. A final rejection yields a top-level exception
with the supplied reply and no partial result. Both paths check the target
collection after the call.

Watch initialization at collection, database and client scope returns
an owned stream. Ask the error accessor about the last attempt before
destroying it. A successful empty first batch binds the cursor, namespace
and session for cleanup. An exhausted command exposes the supplied server
failure and leaves no cursor to kill. The pool case constrains the repeated
find and its final error. The [C runner skips CMAP events](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L1495-L1501).
Use the public pool observer for the checkout group. Require three
failed finds and three checkout/checkin pairs in strict order.
Each checkin returns the connection borrowed in that attempt.
The next borrow may use the same connection. Require error code
2 and both published labels on the terminal error.

The relay consumes only the specified command attempts, after setup.
It leaves the server's failpoint configuration untouched. The ledger
marks the failpoint operation partial. For the optional `findOne` helper,
the C adapter issues a single-batch find limited to one. This checks the
command events and leaves the helper assertion partial. Backoff duration,
cross-server retargeting, pool check-in, mixed retry policies and connection
establishment need further evidence.

### Backpressure within a transaction

The [transaction retry rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#interaction-with-client-backpressure)
also apply to the first statement. The nine published 8.0 programs inject
code 112 with both labels before dispatch. Use one explicit session, the
first transaction number as BSON int64 and `autocommit: false`. Preserve
`startTransaction: true` across attempts of the first statement. Omit the
field on every later command. After an exhausted statement report the
failure, then follow the input program's abort.

All supplied completion failures in this subset carry only overload
labels. Commit retries preserve the initially omitted write concern.
An exhausted commit reports the failure and leaves the C session in its
committed state. An exhausted abort returns success locally and enters
the aborted state. In either case the relay has delivered no terminal
command. An ordinary read after releasing the session must find none of
the pending writes. A delivered commit exposes the exact documents.
Visibility alone makes no claim about when an abandoned server transaction
is reaped. Mixed failures, a lost commit reply and a caller retry after
an uncertain outcome require separate schedules.

## Retryable reads

For [retryable reads](https://www.mongodb.com/docs/v8.0/core/retryable-reads/)
use one explicit session, a fixed dataset and a total order. Withhold
the initial successful reply to find or a read-only aggregate. With retries
enabled, require exactly two identical projected command events and
one copy of each row. With retries disabled, the find must fail after
one event, return no rows and report a socket error.

A lost getMore reply cannot be retried. Require the complete original
batch at the C boundary, independently check the second batch in the
withheld reply, and require a socket error. Destruction can optionally
send one killCursors for the original cursor on the same session.

### Reuse and discard of server sessions

The [runner session programs](mongo80/runner_sessions.py) use separate
clients for setup, the application and final inspection. This gives
the application a fresh server session pool. In the
[explicit and implicit examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-sessions.json#L53-L255)
observe the same session ID on the insert and the subsequent find.
For the implicit case leave the separate explicit handle unused.

For the [network error](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-sessions.json#L256-L466)
close the connection before dispatch of the first insert. Observe
transaction numbers one, one and two on the same session. Inspect
the dirty bit before the first write, after its successful retry
and after the second write. The bit stays set. After destruction,
the find must use a different session ID. Read back the three
documents independently. Server failpoint installation stays open.

### Implicit retry sessions

The [scripted finds](mongo80/implicit_reads.py) use one private replica
peer. Its first reply includes a logical operation time and a
[retryable error](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/retryable-reads.md#L31-L60).
For shutdown code 11600 require a second handshake. For 134 and 262
the script uses the same connection. Require the cursor's session
identifier on both attempts and at cleanup. This is a property of
the [C cursor implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L837-L857).

Keep implicit sessions noncausal. Without a configured level, both
find requests omit the concern. With snapshot or linearizable concern,
send that level without a causal time even after the failed attempt.
Deliver exactly the matching second batch in the order supplied by
the peer. The peer supplies the error directly, leaving installation
of a server failpoint outside the observation.

## Values and predicates

[Terms](mongo80/terms.py) retain BSON distinctions. A plain integer in a
user document denotes int32. `Long` denotes int64 even when small. Boolean,
double, string, null, document, array, binary, ObjectId, regex, Decimal128,
millisecond datetime and logical timestamp values have separate tags.
A timestamp has unsigned 32-bit seconds and increment components.
User rows require exactly
the named fields and values. Array order and multiplicity matter. In
this profile result-document key order is unconstrained. Order of command,
sort and pipeline inputs is preserved.

| Predicate | Satisfaction |
| --- | --- |
| `Number(n)` | Numeric value equals n. Booleans are excluded. An integral constraint further excludes doubles. |
| `Contains(F,A)` | Every field in F matches recursively and every name in A is absent. Other metadata is permitted. |
| `Bag(V)` | Same multiset of ground values, with multiplicities and no order requirement. |
| `Bind(x,K)` | x is fresh and the observed value has kind K. Bind it only on success. |
| `Ref(x)` | The value equals the binding of x including its BSON type. |
| `TimeFloor(x)` | Positive BSON timestamp at or after the previously bound logical time x. |
| `NamespaceIn(db)` | A namespace beginning with the exact database name and a dot, followed by a nonempty collection name. |
| `CollectionOf(x,db)` | The collection suffix of the validated namespace bound to x in database db. |
| `IfPresent(P)` | An optional field or a single optional position in an array. If present, it satisfies P. It cannot introduce handles. |
| `OneOf(P)` | Exactly one whole alternative matches. Each arm exposes the same set of handle obligations in the same order. |
| `OrderedDocument(P)` | Match the exact document and the positions of all fields in a compound key. |
| `ShardResult(M, P)` | Match exactly one entry with a nonempty label and the symbolic member address M. Apply P to the embedded reply. |

The [wire rules](rules.json) use a single-response OP_MSG profile. All
integers in the frame are little-endian. The declared length must equal
the consumed bytes. The response identifies the initiating request. A
kind-1 section supplies a named document sequence missing from the body.
Unknown optional high flag bits are ignored. Unknown required bits make
a reply invalid. A present checksum covers all bytes before the checksum.

### Advertised bounds and C server descriptions

On a default standalone, single-member replica primary or router,
two [hello](https://www.mongodb.com/docs/v8.0/reference/command/hello/)
responses must each advertise wire version 25, 16 MiB for BSON,
48,000,000 bytes per message and 100,000 writes per batch. Require
the configured set name on a replica and `isdbgrid` on a router.
These [capacity checks](mongo80/descriptions.py) concern advertised
values. Oversize requests and batch splitting are independent obligations.

For each profile, create one client with the default configuration
and another with Stable API v1 and zlib. A write selection supplied
with read preferences fails locally. The description list remains
empty. Select a server for writes without preferences and bind its
positive opaque ID. Observe the harness-supplied address, server type,
last update in microseconds, round-trip measurement in milliseconds,
chosen codec ID and the latest hello. The times are nonnegative.

Make a [deep copy](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-server-description.c#L831-L858),
free the source, and repeat the observations on the copy with the
same ID and exact time readings. Look up that ID, check the one-entry
description array and keep a copy across array destruction. Require
the same ID on a read selection. Release the independently owned
handles. Do not free the borrowed URI, hello response or host record.
Use the selected identifier with the
[handshake description getter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_get_handshake_description.rst).
Require the same endpoint, ID, role and advertised capabilities. The
monitoring and initial connection responses can have different contents
and timings. Release this handle independently. Selection and discovery
issue no application command events. In a separate history, send a ping
to the saved server ID after freeing the description. Require the same
server ID on the command-started callback. These checks use one known
destination per client.

### Client reset and destruction

The [single-client schedules](mongo80/client_lifetime.py) exercise a
replica primary and a router. Start an explicit session, read its ID
and pass it to the generic command helper for a ping. Require that ID
and no transaction number in the command-started callback.

| Schedule | Effect before destruction | IDs in the final endSessions |
| --- | --- | --- |
| Release | Return the session to the pool | The original ID |
| Clear | Release, then reset the client | No command |
| Invalidate | Reset with the session still held, use an implicit session, try the stale handle, then release it | Only the fresh implicit ID |

Follow the [pinned reset test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-client.c#L3283-L3345).
Reset is silent. Appending the old handle to options succeeds, but
the subsequent command must fail locally with an invalid session ID.
Require a nonempty diagnostic and no started event for that failure.
Observe [client destruction](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client.c#L2621-L2677)
with callbacks still registered. If sent, endSessions targets admin
without a top-level session ID. The void destructor has no public
server acknowledgment. These histories exclude pooled clients.

### Document and batch boundaries

The [boundary model](mongo80/boundaries.py) exercises three
[published limits](https://www.mongodb.com/docs/v8.0/reference/limits/)
on a standalone. It checks stored state separately after an error.

* One document contains int32 `_id`, int32 `n` and an ASCII string
  `v`. Its encoded length is `5 + 9 + 7 + 8 + len(v)` bytes. Choose
  the payload for exactly 16 MiB. Permit a change of `n` to another
  int32. Changing it to an empty string would add one byte. Require
  an item error, zero modifications and the same `n` and
  [BSON size](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bsonSize/).
* Count nonempty objects and arrays along the deepest path in the
  stored document. The nonempty root counts once. The
  [storage test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/write_max_user_bson_depth.js#L1-L22)
  excludes an empty leaf and reserves 20 levels for system use.
  The [depth declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/bson/bson_depth.h#L36-L69)
  set the default absolute limit to 200. For each new process, read
  `maxBSONDepth` and subtract the reserve. Verify storage at 180 by
  default, at 100 with an explicit setting of 120, and at the minimum
  of one with an explicit setting of 21.
* Require ordered insertion to stop with item error Overflow at the
  first document one level over the storage bound. Read the exact
  surviving prefix. Test empty leaves, alternating objects and arrays,
  and object-only paths. For dotted updates, replacements and pipeline
  results, allow the limit and require zero changes on overflow. Check
  the full stored row after each operation.
* Keep the [manual limit](https://www.mongodb.com/docs/v8.0/reference/limits/#mongodb-limit-Nested-Depth-for-BSON-Documents)
  of 100, counting even empty containers, as an independent prediction.
  At 101 and 102 levels on the default deployment check both the
  predicted rejection and the corresponding unchanged data separately
  from the versioned storage requirement.
* Encode 100,000 and 100,001 documents in separate OP_MSG sequences.
  The first two documents share one identifier. All later documents
  use another identifier. The last document in the compact plan
  repeats to fill the declared sequence. At the limit an ordered
  insert stops on the second document with its first write intact.
  Above it require rejection before the first write. This does not
  establish successful execution of 100,000 distinct writes or the
  client's splitting behavior.

### C settings and owned handles

The [driver-settings histories](mongo80/client_settings.py) use
an original and a copy. Require an empty command event list for
local operations. Reject a changed lifetime schedule before dispatch.

* A [nullable boolean](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-optional.c)
  starts at `(present, value) = (false, false)`. Setting `b` produces
  `(true, b)`. Copy transfers both fields. Initializing or changing
  the source afterwards leaves the destination intact.
* Only the exact string `1` denotes Stable API v1. Require a failed
  parse to leave the supplied output unchanged. Reverse conversion
  of an unnamed version gives a null pointer.
* A fresh v1 object has two absent flags. Set strict to false and
  deprecation errors to true. Copy, reverse the original flags and
  release the original. Inspect and install the copy on a fresh client.
  Reverse both flags on the copy and release it. The subsequent
  insert and find must still send the declared version and both
  original flags, including the explicit false value.

* A read concern without a level leaves existing command options
  untouched. After a setter the next append must reflect the
  current string, including a locally stored unknown level. Server
  acceptance of that level is a separate obligation.
* Read preferences preserve tag order and the empty fallback. Check
  all five modes. For primary, any tags, a staleness constraint or a
  nonempty hedge invalidate local consistency. The local check of a
  non-primary mode accepts positive staleness values and the disabled
  sentinel. It gives no assurance about a particular topology. The
  two deprecated hedge accessors are exercised only as local metadata.
* A write concern has separate validity and acknowledgment
  predicates. Numeric zero with journaling requires an acknowledgment
  but fails validation. A failed append leaves the original options
  intact. Check numeric, tag and majority forms, explicit false
  journaling, omitted zero timeout and a timeout above 32 bits. Keep
  nonzero timeouts as BSON int64 through copies and serialization.

### Reusable findAndModify options

The [builder model](mongo80/client_modify.py) keeps two independent
handles. Each starts live with no sort, update or fields, an empty
extra document, flags zero, bypass false and a zero millisecond limit.
Use the [pinned driver implementation](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-find-and-modify.c)
for local accessors, including `get_extra`. A non-null document replaces
one stored value with a copy. A null setter fails and preserves that
value. Get returns a fresh copy, empty when unset. Append concatenates
disjoint extras in order, including a successful null no-op. Mutate and
free the caller's BSON after each set or get. Destruction ends the
handle lifetime. Exercise the full unsigned range of the time limit
locally and restrict submissions to signed positive limits or zero.

The [submission](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-collection.c#L2310-L2348)
takes just the collection, filter and handle. Emit populated documents
and extra options. Bits 1, 2 and 4 enable remove, upsert and new.
Disabled flags, false bypass and zero timeout must be absent. Reuse
the object through success, attempted null replacement, bypass of a
validator and rejection after clearing bypass. Require the [documented
image](https://www.mongodb.com/docs/v8.0/reference/command/findAndModify/)
and a subsequent read of all survivors. Duplicate extra names, time
limit overflow on the wire and conflicting flags are outside this rule.

### C session and transaction options

The [option histories](mongo80/client_txn_opts.py) cover local values
and explicit sessions on the replica profile. Use the [C implementation](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-client-session.c#L269-L554)
for ownership and getters. Use the [transaction specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md)
for effective settings and their application to commands.

1. A fresh transaction option has three null policy pointers and a
   zero commit limit. Test a signed 64-bit limit above 32 bits locally.
   Setter inputs and clones have independent lifetimes. A getter for
   default options borrows from its session option. Inspect through
   an owned clone before changing or destroying that clone.
2. Let `C` be the caller's optional causal flag and `S` the snapshot
   flag, initially false. The getter returns `C` if set, otherwise
   `!S`. Snapshot time has separate presence and two unsigned words.
   A zero time is distinct from absence. Starting with both modes
   enabled or supplying a time without snapshot must yield a session
   error. Retain a supplied time on the live snapshot session after
   its source is changed and freed. No snapshot read at an arbitrary
   historical time is implied.
3. Install transaction options by copying each supplied policy and
   nonzero limit. Test repeated installation with just a read concern.
   At start, use the client's policies, then the session defaults, then
   explicit transaction overrides in the same field order. Defaults
   selected on a previous transaction cannot leak an override into
   the next one.
4. Check the creating client, flags and absence of pinning or dirty
   state. Repeat the local append to existing options and require a
   stable int64 session handle. Only the logical session UUID binds
   wire traffic. The transaction getter returns null before start and
   after completion. During a transaction it gives an owned snapshot.
   Check that changing this snapshot preserves the next observation.
   Monitor first-statement concern, commit limits and acknowledgment
   across two commits and an abort. Read back the survivors.

### Application transaction callbacks

The [option examples](mongo80/runner_callbacks.py) start from an
empty collection. Apply the concerns at the level named by the
[published case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-transactions-convenient-api.json).
Client defaults use local reads. Session defaults and explicit
call options request majority reads. All three set w to one.
Without a declared concern omit both fields. Observe the read
concern on the first insert and the write concern on commit.
Check the nested insert reply separately from the outer callback
result, then read the collection after destroying the session.
The session with defaults belongs to client0 even though its
entity name ends in 2.

The [callback programs](mongo80/callback_client.py) use the
[convenient transaction algorithm](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/transactions-convenient-api.md#L148-L191)
and the [C return and ownership rules](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-client-session.c#L1024-L1126).
Start with a committed row numbered zero on the session. Attempt
`i` inserts row `i` on that session in a new transaction. Count
callback invocations and check the complete ordered list of command
events with transaction numbers, concerns, options and identifiers.

| Callback outcome | Driver action | Observable effect |
| --- | --- | --- |
| Return true while active | Commit | Keep this attempt's row |
| Commit or abort inside the callback | Return without another completion | Keep the row only after commit |
| Return false without a label | Abort if active and propagate | No row from the attempt |
| Report a transient error | Abort, back off and retry within the limit | A new attempt uses a new number |
| Report an uncertain result after a manual commit | Propagate the callback error once | The completed insert survives |
| Supply unacknowledged transaction options | Fail at start | No callback and an initialized empty reply |

These bounded programs provide their own application errors. One
deliberately reports uncertainty after the manual commit succeeds.
Count one to three attempts, then verify completion state and
read the collection. Network failure during commit, timeout exhaustion
and the precise jitter distribution require separate checks.

### Commit results from a synthetic peer

The [commit programs](mongo80/client_commit.py) provide a local
session-capable router description, an acknowledged insert per
attempt and finite replies. Use the [transaction error labels](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L720-L784)
and [convenient API](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/transactions-convenient-api.md#L172-L191).
The driver's interpretation of these replies is the subject of
the checks. They establish no durability or server error generation.

* For a write concern timeout on commit, retry just the commit on
  the same number with majority and a 10,000 ms write timeout.
  Preserve the distinct 20,000 ms commit limit. Include two such
  errors in succession.
* For a transient label on commit, begin the next attempt with the
  original options. Test both orders of transient and unknown results.
* Propagate an authorization error without retry. Even with an
  unknown result label, propagate `MaxTimeMSExpired` without retry,
  including on the second commit. Exercise the [nested code 50](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-session.c#L937-L962)
  on the first commit, after retrying commit alone and after restarting
  the transaction. Require a false return, C error code 50, the intact
  nested error under `ok: 1` and an unknown commit result label. The
  next exchange must end the session.
* Check the public return, command-started events, OP_MSG fields and
  exact insert sequence. Bind one session UUID at the first wire
  request and another through the session API. Require equality and
  exactly one matching `endSessions` on admin at clean client teardown.

### Scope and concern precedence

The [ownership model](mongo80/client_owners.py) tracks the read
level, numeric write acknowledgment and read mode of a URI, client,
database and collection. A setter stores a copy. Opening a child
or copying a handle snapshots the current tuple. Along each path,
destroy the source of a setting before reading the destination.
The initial URI has no database. After a valid setter, a dotted
database name fails and the last valid name remains. The new client
retains its own default database after the URI changes and is released.
All URI changes operate on an owned copy of the private test endpoint.

On each command handle, including copies whose parents have been
released, run two inserts, two reads and three
[`$out` pipelines](https://www.mongodb.com/docs/v8.0/reference/command/aggregate/#command-fields).
A write gets only its write concern. A read gets only its read
concern. A combined operation uses both. For either applicable
direction prefer the explicit command option over the handle
default. An override lasts for exactly one call. Read the complete
destination in identifier order after each pipeline. Each command
requires one matching monitoring event and its own successful reply.

### OP_MSG response streams

The [stream model](mongo80/exhaust.py) follows
[OP_MSG turn taking](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/message/OP_MSG.md#L134-L165)
and [awaitable server monitoring](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md#L326-L357).
Use a dedicated socket on an otherwise idle standalone, primary or
router. Initially the client owns the turn. Only a getMore or an
awaitable hello may offer the server additional turns with bit 16.
For each logical reply apply the following transition.

1. When the client owns the turn, send the request with a fresh id.
   Otherwise send nothing. In either case the reply's responseTo must
   equal the id of the preceding message in that chain. Require unique
   reply ids within a chain.
2. Check the envelope, optional checksum, body, result and local bindings.
   Bit 1 in the reply requires permission from the originating request.
   A zero cursor id or an error ends the chain with bit 1 clear.
3. If bit 1 is set the server retains the turn. Otherwise a remaining
   logical step requires a fresh request with the latest bound handle.
   Closing the socket cancels a bounded observation of a continuous stream.

For nine ordered rows take two in the first batch and require successive
sizes 2, 2, 2 and 1. Exercise ascending find and descending aggregate,
the latter with checksummed getMore. Any of the eight choices of turn
after the three nonterminal refreshes is legal. Require error 43 when
reusing the closed handle and a successful ping on the same socket.

Bind the topologyVersion pair to a process ObjectId and a nonnegative
int64 counter. Reject a request with only one of topologyVersion and
maxAwaitTimeMS. On an unchanged topology require the same pair after
one ordinary await and three further awaits with permission to stream.
Each interval is 100 ms. For the k-th reply since the last explicit
await, require at least k times 95 ms of elapsed monotonic time. This
test allowance of 5 ms per interval accounts for timer resolution and
the cumulative check allows queued replies. It grants no latency
guarantee. Topology changes during that observation are outside this case.

For the C driver check an incompatible limit locally, then drain a
valid exhaust cursor and reuse the client. Count monitoring events per
logical refresh, including those satisfied with pushed replies. Keep
the driver option out of the BSON command. A monitoring event alone
cannot establish which flags were on the wire.

### C driver stream peer

The [client script](mongo80/client_exhaust.py) assigns separate
obligations to request flags and reply handling. Each uses one private
connection and the same initial find options. The peer advertises
wire version 25 without sessions, retries or compression. Its cursor
has id 123 until the terminal zero. Every explicit request has one
body with the specified database, collection and cursor arguments.

* `client.exhaust_flag` requires zero request flags on the first find.
  The [C driver's test](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-exhaust.c#L577-L605)
  explicitly expects bit 16. The
  [OP_MSG rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/message/OP_MSG.md#L151-L165)
  prohibits this. Two separate one-batch programs check the entire
  flag word for zero and for exactly bit 16 respectively.
* `client.exhaust_receive` considers all three-bit words in
  `{0, 1}^3`. Each bit describes moreToCome on one nonterminal
  getMore reply. Push the next reply for 1 and require a fresh
  getMore with bit 16 for 0. Clear moreToCome on the last reply.
  For a word of weight k expect six logical events and 6 − k requests
  including an ordinary find on the same connection after iteration.
  Check all flags except the bit scored by the first predicate on
  the initial find. Fail on early client activity before a push,
  an unexpected request, a reconnect, an incorrect monitoring event
  or an incorrect row. These cases cannot satisfy the flag predicate.

### C driver batch splitting

The [client-only model](mongo80/client_batches.py) fixes the input
array, endpoint limits, handshake, command sequence, per-batch
acknowledgments, monitoring events and final C result before a
connection opens. A new process calls `mongoc_collection_insert_many`
against one private TCP peer. The peer can bind response identifiers
to request identifiers. It has no upstream connection, storage,
sessions, retries, authentication or compression.

For a call with `N` unique int32 identifiers numbered from zero,
let `D` be the sorted set of positions whose identifiers already
exist. Let `L` denote the advertised write count. In the count-only
cases take successive slices of width `L`. In the padded cases each
document uses 1,524 bytes. Allow 4,096 bytes per message. Two fit
with up to 1,024 bytes of framing and metadata. Three exceed the
budget even without framing. Use width `min(2, L)` and check the
entire actual frame length. An exact multiple has no empty tail.
Check each message's database, order flag, body, single documents
sequence and encoded bytes. Require a command-started event with
that batch as an array.

For a slice starting at `s` return duplicate-key item errors at
`d - s` for conflicts `d` in the slice. In ordered mode return
only the first error and stop. In unordered mode send all slices.
Independently require the C caller to see the original positions
in `D`, truncated to one error for ordered writes. For ordered
failure the inserted count is `min(D)`. In all other item-level
cases it is `N - |D|`. On a separate command-level denial at `s`,
require a false return, the server error, `s` prior successes and
the raw command error in `errorReplies`. No subsequent command is
allowed. The strict ordered item-error rule comes from
[InsertManyOptions](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1139-L1153).

The separate [2.6.1 batch loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-command.c#L756-L775)
uses command failure to stop an ordered write. For the same successful
command envelopes with item errors it continues to the next slice.
Check the sum of each slice's successful prefix and the first error
in each affected slice at its original index. A pass here gives no
credit toward the stop rule.

### Expected collection identity

The [identity histories](mongo80/collection_guards.py) bind the UUID in
`listCollections` before issuing a command. Repeat each case with
the UUID of a live neighbor, then with one from a dropped generation
of the original name. The new generation must have a different UUID.
On mismatch require code 361, database, supplied identity, expected
name and actual name. The last field is null for a retired identity.
Check all rows, indexes and identities again on both collections.
Use a deliberately invalid insert to distinguish acceptance of a new
validator from an unchanged collection. After rename check both names.

For [individual writes](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/collection_uuid_write_commands.js#L10-L53)
require one failed item at index zero and no effect. For `bulkWrite`
put the UUID on the namespace entry and check the full error cursor
and all six summary counts. For reads and catalog changes require
a command error. These cases use a standalone and a single target.

### Statement numbering

Use two entries on each insert, update, delete and bulkWrite.
[The write grammar](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/ops/write_ops.idl#L193-L213)
assigns consecutive numbers from `stmtId` or uses one `stmtIds` entry
per statement. Both forms together and mismatched lengths fail before
any write. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/write_command_duplicate_stmt_ids_validation.js#L69-L100)
allow repeated −1 placeholders and a mixture of placeholders and
assigned numbers. An assigned number twice or a number below −1
requires InvalidOptions. Test the original records after a failure
and the full transformed result after success. Retry behavior on an
identified session is a separate obligation.

### The 8.0 handshake exception

The [server-only handshake histories](mongo80/legacy_hello.py) use
the [legacy exception](https://www.mongodb.com/docs/v8.0/legacy-opcodes/#op_query)
on the first message of a fresh socket. Allow `hello`, `isMaster`
and `ismaster`. Pair the secondaryOk flag with a return count of
`-1`, and no flags with a count of `1`. Each OP_QUERY sets the
namespace to `admin.$cmd`, skips zero documents and omits the selector.
Require a correlated OP_REPLY without cursor or query errors, a
closed cursor, position zero and one BSON document consuming the
remaining payload. Ignore advisory and reserved reply flags.

The modern command requires the writable primary field. For the two
legacy names use [the driver discovery precedence](https://specifications.readthedocs.io/en/latest/server-discovery-and-monitoring/server-discovery-and-monitoring/)
and accept the `ismaster` reply field only as a fallback when
`isWritablePrimary` is absent. Continue with OP_MSG hello and ping
on that same socket. These checks grant no support for ordinary
OP_QUERY commands and no command-table credit. The server exception
does not instruct new drivers to send hello using a legacy opcode.

### C driver runtime and release

The [release history](mongo80/driver_runtime.py) has its own process.
Call [init and cleanup](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/includes/init_cleanup.txt#L1-L5)
exactly once, enclosing the version queries. Require a normal return
from each void function and a clean process exit. No client, URI,
server connection or command event is involved. Resource reclamation
after exit is outside the observation.

The source check reads [VERSION_CURRENT](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/VERSION_CURRENT)
from the verified archive and checks it against the release pin.
Require the loaded library to return that string and its three
numeric components, following the [C driver version test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-version.c#L6-L16).
For a requested version `(a,b,c)` the
[minimum check](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-version.h.in#L89-L101)
returns the boolean value of `(major,minor,micro) >= (a,b,c)` in
lexicographic order. Exercise equality and both sides at each component.

When a deployment requires the C adapter, verify the release history
digest and check the compiled adapter in a separate process before
starting the deployment. A mismatch stops setup. This precondition
gets its own report entry and contributes no server steps or witnesses.

### Local structured logging settings

The [local programs](mongo80/log_settings.py) run in fresh processes.
Remove inherited `MONGODB_LOG_*` entries and inject only the settings
in the verified program. No log path or client is configured. Initialize
each [level](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_structured_log_get_named_level.rst#L14-L26)
and [component](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_structured_log_get_named_component.rst#L14-L26)
lookup with a known output value. Unknown names return false and
preserve that value. Check all canonical names and the aliases
`off`, `warn` and `info` without regard to ASCII case.

Observe all four components and the document limit at construction,
after an explicit override and after calling both environment readers.
The [level reader](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-structured-log.c#L336-L366)
applies the global setting before component overrides. In this pinned
release the [internal lookup](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-structured-log.c#L196-L214)
also returns false for an absent variable. Require a true result only
when all five levels parse. Valid settings still take effect.

The [length reader](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-structured-log.c#L296-L334)
leaves the value unchanged on absence or invalid input. Only absence
succeeds in those two cases. Check zero, decimal lengths, the maximum
of 2,147,479,551, its successor and mixed-case `unlimited`. This
limit concerns logging in the pinned library. No document of that
size is allocated. These checks make no claim about warning delivery
or server-side logs.

### Local connection string parser

The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-connection-uri.c#L382-L486)
registers three groups of tests outside the unified runner. The
[extractor](../../../tests/mongodb/contract/published_uri.py) locates
every JSON case and both reasons when one description appears twice
in the skip table. Of 335 inputs, 22 have explicit skip entries for
unsupported options or a client-only configuration. Keep those entries
in the inventory without passing credit. The remaining 313 cases form
the [local parser model](mongo80/uri_parser.py).

For each published URI, start with no handle. Require a non-null result
and no error on a valid parse. On an invalid parse require a null result
and a populated error, then stop. A boolean warning expectation applies
independently of success. An absent or null warning leaves logging open.
Use the driver's own warning callback. Preserve explicit expectations
even for inputs where the [C tests permit exceptions](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-connection-uri.c#L87-L158).

The independent [uri-release profile](mongo80/uri_release.py) applies
only to libmongoc 2.6.1. It exercises 38 exceptions to the published
fixtures and 22 exclusions. Retain the published validity and warning
checks for all original programs. No release result can supply a
passing verdict for an excluded or failed public case.

* Reject four dotted authentication database names with an invalid
  database argument. Reject five non-boolean GSSAPI hostname modes.
  The [mechanism checker](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-uri.c#L1942-L1958)
  admits only the two legacy spellings.
* Of 25 eager-error candidates, require rejection with command invalid
  argument on 23. The malformed read preference tag list also warns.
  Malformed `enableOverloadRetargeting` and unsupported `maxIdleTimeMS`
  warn and leave the offending option absent. Their URIs are valid.
* Four negative timeouts parse without a warning. Require both the
  option document and the int32 accessor to preserve −2. The upstream
  runner emits its own warning after parsing. It is never an observation
  of a parser callback.
* The [excluded inputs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-connection-uri.c#L388-L425)
  include 21 unsupported pool, timeout and proxy configurations.
  Require warnings, omission of unsupported fields and preservation
  of recognized options in mixed inputs. The last case parses the
  OIDC mechanism with the external source. It cannot establish client
  authentication.

For an accepted input, require the original URI string and the selected
[host, credential and option fields](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-string/tests/README.md#format).
Compare the host multiset with the C runner's default port of 27017.
The optional host type is outside this check. Preserve boolean, string
and integer values, ignore case in option names and project legacy
boolean mechanism properties as lowercase strings. Null credential
selectors make no assertion. Read the compressor and tag lists in
order using the dedicated APIs. Destroy the owned URI after its
borrowed values are read.

The adapter accepts a separate parser mode before creating any client.
It takes only reviewed synthetic inputs over a private pipe. It does
not use the hosts, resolve SRV records, open socket paths or pass any
parsed URI to a client. These local programs are excluded from all
deployment totals. Their verdicts say nothing about DNS, authentication
or applying an option to a live connection.

#### Separate URI handle controls

When the cross-driver fixture requires a URI handle and the C
release requires rejection, keep every getter and destroy call
on the original program. If the handle is missing those calls
remain blocked. Build a separate [parser program](mongo80/uri_controls.py)
from the two source requirements before testing the driver. Each
program uses a fresh local parser and a distinct name. No control
can supply a verdict to an original program.

* For the four dotted names, change only the dot in the database
  to an underscore. Retain both socket paths. Check the hosts,
  database and default authentication source separately.
* For five extended canonicalization values use the legacy parser
  spellings `true` and `false`. Preserve all other URI fields.
  This is a syntax control with no authentication operation.
* For the 23 eager parser errors choose a typed value from the
  accepted examples in the C driver's published tests. Retain
  the compressor and check it alongside its level. For tags and
  the staleness limit specify a compatible read mode. First require
  the original error with that mode present, then change only the
  option value and check the getter.

On every accepted input require construction without a warning
or error, a byte-for-byte match with the new URI string, each
applicable getter, and destruction of the handle. The 32 controls
include calls corresponding to all 91 positions that depend on the
original handles. Compare API names and arguments in order even
when an extra getter is required to inspect the corrected field.

### URI settings and copies

The [namespace cases](mongo80/uri_names.py) use synthetic strings
only in the parser process. Check the [release tests](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-ns-validation.c#L215-L294)
for path decoding, authentication source validation and setters.
Require different reasons for decoded periods and zero bytes in
the path. A bad authentication source must omit the supplied
marker from its error or warning, including the escaped case.
The parser with an error parameter returns the diagnostic directly.
The other constructor logs a warning. A rejected setter logs an
error and leaves the old value intact. Reset logging for each call
and require the subsequent valid setter to be silent.

The [option inventory](inventory/uri_option_types.jsonl) pairs the
[public macros](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-uri.h#L36-L88)
with the [four predicates](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-uri.c#L865-L944).
For each spelling and an unknown key, test each predicate under ASCII
case changes. Nine names have no scalar predicate. Both integer
predicates accept `wtimeoutms`. Also check the deprecation warning for
the boolean classification of `canonicalizehostname`.

The [settings histories](mongo80/uri_settings.py) run in the same private
parser process mode. Treat a URI as its unchanged input string and
independently stored hosts, database, credentials, options and ordered
compressors. Presence queries inspect stored keys. Typed reads and writes
first translate the six deprecated SSL names. Check storage types as
BSON values. A typed read returns its supplied fallback for an absent or
mistyped value. Integer zero also selects the fallback. An explicit
`false` or empty string survives. A 32-bit read of an overflowing
64-bit value must warn and return the supplied fallback.

Check each rejected update against the last accepted value, including
the heartbeat minimum of 500 ms, zlib limits, application names of 128
and 129 UTF-8 bytes, and monitoring modes. Copy the handle, change the
original, destroy it, then read the surviving copy before destroying it.
On a separate path check that percent decoding occurs once, preserves
literal plus signs and rejects malformed escapes, embedded NUL and
invalid UTF-8 with a warning. Reset the warning observation on every
call. These programs and the [URI owner tests](mongo80/client_owners.py)
select all public functions in the URI header. Selection alone gives
no guarantee for untested values or combinations.

### Private socket and stream calls

The [socket programs](mongo80/socket_calls.py) select all public functions
in the pinned [socket](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-socket.h#L54-L95)
and socket stream headers. They require a quiet POSIX loopback pair.
The listener binds IPv4 loopback at port zero. The caller learns its
assigned address, attempts a nonblocking accept before connecting,
then connects and accepts one owned endpoint. Host name spelling is
platform dependent. Require a nonempty string and free it.

* Model each direction as a byte queue followed by an optional EOF.
  A contiguous send appends the payload. A vectored send appends the
  concatenated buffers. Readiness holds on data or EOF. A closure
  probe leaves the queue unchanged and may report closed only after
  all pending bytes are read. Read one byte per raw call to allow any
  packet boundaries. Require zero bytes at orderly EOF.
* An empty, open receiver returns `-1`. Require `EAGAIN` on immediate
  return and `ETIMEDOUT` on a depleted positive wait. The next
  successful receive clears the stored error.
* A socket stream owns its socket. Its getter returns a borrowed
  reference. Use a two-buffer read with the full requested minimum,
  then check the payload, retry flag and timeout flag. Only the owner
  closes and destroys the underlying socket.

The [accept](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_socket_accept.rst#L19)
and [connect](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_socket_connect.rst#L23-L30)
pages describe milliseconds. The [shared wait](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-socket.c#L186-L202)
subtracts the monotonic microsecond clock before converting to poll
milliseconds. Use absolute monotonic microseconds for ordinary
calls. On two separate empty listeners, supply an absolute expiry
120 ms in the future in each unit. Neither listener has a client.
Require no accepted socket and at least 118 ms on the monotonic
clock, accounting for the conversions to whole milliseconds. A
one-second interrupt bounds a poll when the clock units differ.
An interrupted accept or an enclosing process timeout fails the program. The ready
connect exercise cannot establish its own positive wait duration.
Large partial sends, TLS, IPv6 and
cross-platform differences remain separate.

### Private TLS streams

The [OpenSSL programs](mongo80/tls_streams.py) use the
[TLS stream API](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-tls.h#L31-L42)
with fresh roots and leaf credentials on a private socket pair. The
client verifies the chain and the DNS or IP subject alternative name.
Only the driver test server uses the
[server role](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-tls.c#L137-L154).
Neither the verification name nor the issuer selects a destination.

1. Copy the default options per endpoint. After wrapping the socket,
   require the TLS getter to identify that wrapper. Follow the public
   base getter back through every layer to the original socket stream.
2. Before the server starts, a zero-timeout
   [handshake step](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-tls-openssl.c#L560-L616)
   on the client must request a poll direction without reporting a
   terminal error. A bounded blocking call against an idle peer fails.
3. Run paired blocking calls concurrently, each owning one stream.
   Require two successes for a trusted root and a matching name. For
   a wrong DNS name, wrong IP or unrelated trust root require a failed
   handshake, a stream socket error and a nonempty message at each end.
   A failed connection permits no application I/O.
4. On success, exchange distinct binary payloads in both directions
   using different vector boundaries for each write and read. In the
   buffered case, repeat the layer checks after adding the buffer.
   Close and release only the outer owner on each side.

The scope is the pinned C driver with OpenSSL on POSIX. These calls
give no server credit and make no claims about TLS versions, certificate
revocation, platform-specific providers or deployment authentication.

### Negotiated message compression

The [connection model](mongo80/wire_compression.py) starts on a new
standalone socket with a plain `hello`. In the default profile all three
[server compressors](https://www.mongodb.com/docs/v8.0/reference/program/mongod/#std-option-mongod.--networkMessageCompressors)
are enabled. Let `C` be the ordered offer and `S` the supported set.
Require the [hello field](https://www.mongodb.com/docs/v8.0/reference/command/hello/#mongodb-data-hello.compression)
to be `[c for c in C if c in S]`, omitted for an empty intersection.
Test one empty offer, all singletons and all permutations of three.
The client uses the first common name for eligible operations on that
connection. The [driver specification](https://specifications.readthedocs.io/en/latest/compression/OP_COMPRESSED/)
excludes handshake and credential-bearing commands from compression.

For [opcode 2012](https://www.mongodb.com/docs/v8.0/reference/mongodb-wire-protocol/#op_compressed),
copy the initiating and response IDs and replace the 16-byte header.
The envelope has length `25 + len(block)`, inner opcode 2013, the exact
length of the uncompressed payload after the original header, and a
one-byte identifier (1 Snappy, 2 zlib, 3 Zstandard). Decode the block
with that identifier. Reconstruct the original header before checking
flags, CRC-32C, sections, BSON and the request ID. Enforce the frame
budget before allocating the output. Each response, including the
initial hello, may be plain or compressed with a common codec.

Carry a checksummed ping, document sequences, an unacknowledged write,
ordered cursor batches and an exhausted handle error through the same
connection. All use existing command transitions. Negative framing
checks use synthetic in-process bytes.

The `compression-negotiation` suite fixes the server configuration
before any connections open. The server set is the default three
algorithms, any singleton, any pair or
[`disabled`](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/compression_options.js#L29-L38).
For each of these eight sets, enumerate all 16 distinct ordered client
offers without repetition, including the empty offer. For example, an
offer of Zstandard, zlib and Snappy on a server configured for Snappy
and zlib requires the list `["zlib", "snappy"]` and selects zlib.
When there is no common codec, retain a usable plain channel through
the same write, cursor and error sequence.

For a [new socket](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/handshake.md#L66-L74)
discard the old negotiation. Require a fresh uncompressed handshake, a
different positive `connectionId` and the response to the new offer.
Try each ordered change among no compression and the three singletons.
On plain sockets insert before closing and read on the next connection.
On TLS check a ping before and after the change. Verify the server's
identity on each socket and omit the
[CRC-32C checksum](https://www.mongodb.com/docs/v8.0/reference/mongodb-wire-protocol/#checksum)
on both the TLS request and reply, including inside compression.

For each single compressor, open a nine-document cursor with a batch
size of two. After the first batch request exhaust and check the four
remaining batches. Decode each reply independently and preserve the
correlation chain across pushes. Check a second request with the
exhausted handle and reuse the connection for ping. The
[8.0.38 Snappy test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/exhaust_compression.js#L13-L39)
requires compression of successful exhaust batches. Retain the public
permission to reply in plain frames for errors and the two other
codecs. No covered request wraps a legacy opcode.

#### libmongoc compressor configuration and transport

Use [a private URI copy](mongo80/client_compression.py). Borrow the
original with `mongoc_client_get_uri`, copy with `mongoc_uri_copy`,
[replace the list](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_uri_set_compressors.rst)
and verify the ordered document keys with `mongoc_uri_get_compressors`.
Empty and null clear the list. An unknown entry warns and is skipped.
The original remains unchanged. Construct a new client from the copy
and modify the copy again. Its client keeps the original selection.
Every configuration step has zero command-started events.

For the [pinned 2.6.1 scanner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-scanner.c#L798-L809),
a direct, non-load-balanced client without a Stable API declaration
uses the [8.0 handshake exception](https://www.mongodb.com/docs/v8.0/legacy-opcodes/#op_query)
for `isMaster` on `admin.$cmd`. With Stable API v1 it uses OP_MSG
`hello` on admin. The [driver specification change of June 5, 2026](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/handshake.md#L661-L664)
requires OP_MSG for all handshakes in conforming drivers. The legacy
case describes the pinned C release only. Both variants advertise the
configured preferences on the first plain message of each connection.

Each server set and each ordered client offer above is also tested
with both C handshake choices. Inspect the complete original offer,
even if only the last compressor can be used. Require the first
common compressor on all three application messages or ordinary
OP_MSG for all three when there is no match.

The test relay accepts only these registered standalone histories. It
observes outgoing handshake fields, application command names and codec
IDs. Server responses pass through unchanged. Check the application
message sequence `insert, find, getMore` and the chosen codec separately
from command-started events, error status and cursor contents. No raw
message or application value is retained in the transport report.

### Native BSON types and scalar comparison

The [tag inventory](inventory/bson_tags.jsonl) joins the
[manual type table](https://www.mongodb.com/docs/v8.0/reference/bson-types/)
to the [libbson enum](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libbson/src/bson/bson-types.h#L203-L228)
by unsigned byte. For each signed selector s the wire byte is s modulo
256. The zero document terminator is outside the table. In particular,
MinKey has selector -1 and byte 255. MaxKey has selector and byte 127.
Both have empty payloads. Check native tags, nested values, the two code
forms and widths during insertion, cursor iteration and journaled recovery.
The [type model](mongo80/bson_types.py) covers all 21 rows for this
storage and type-selection profile. The inventory also marks deprecated
types. Undefined has no payload. A DBPointer carries a length-prefixed
namespace and an ObjectId. Symbol preserves a UTF-8 value under its own
tag. The contract uses native BSON fields supplied to libbson so a text
parser cannot substitute null or an ordinary string.

For [MongoDB 8.0 null equality](https://www.mongodb.com/docs/v8.0/reference/bson-types/migrate-undefined/),
direct equality, explicit `$eq` and `$in` containing only null select a
missing field, null or an array containing null. A scalar Undefined or
an array whose only null-like element is Undefined fails these tests.
Its BSON type is still queryable using selector 6. In an equality
`$lookup` with a null or missing local key, include foreign null and
missing fields and exclude scalar Undefined. Other joins involving
deprecated values remain outside this domain.

The [query operator](https://www.mongodb.com/docs/v8.0/reference/operator/query/type/)
accepts numeric and string selectors. Evaluate it on a present field and
on the immediate members if that field is an array. The number alias
recognizes int32, int64, double and Decimal128. The
[expression](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/type/)
returns one alias for the value as a whole, including array. It reports
missing for an absent path. A validator's bsonType property also inspects
the value itself. Neither integer -1 nor a singleton array of MinKey is a
scalar MinKey. Stored JavaScript values are inert data in these histories.

The [simple comparison model](https://www.mongodb.com/docs/v8.0/reference/bson-type-comparison-order/)
first orders supported scalar types and then compares their values. Missing
and null tie for sorting. Doubles, decimal values and integer widths use a common
numeric order. Compare UTF-8 strings by bytes. For BinData compare length,
subtype and unsigned payload bytes in that order. Dates precede timestamps.
Use a unique final key to resolve ties and check both scan and hinted reads.
Aggregation compares across these types. Group extrema exclude null and
missing values when a present operand exists. Update extrema initialize an
absent field and require a strict comparison for replacement. Ordinary
numeric, symbol and string, document, array, binary, ObjectId, boolean,
date and timestamp query ranges retain their type brackets.

### Expressions in selectors

The [expression cases](mongo80/selector_cases.py) apply a single
predicate to `find`, `$match`, `count` and `distinct` on the identifier.
For each case require the same membership, with an explicit order
on both cursor results. An expression can appear alongside a field
predicate or inside a logical branch. Keep the same input document
and command bindings through `$and`, `$or` and `$nor`. Compare whole
expression values in BSON order. For example, `{a: 1}` can select a
row containing `[1]`. The additional condition
`{$expr: {$ne: ["$a", 1]}}` keeps that row and excludes a scalar one.

For boolean conversion, reject a row for false, null, missing,
undefined or numeric zero, including a negatively signed decimal
zero. Empty strings, empty arrays, documents and nonzero numbers
pass. An array holding a false value is itself true. The fallback
in `$ifNull` accepts zero and false but skips missing, undefined
and null. Exercise both `$cond` forms and ordered `$switch` cases.
Unsupported symbolic values cannot satisfy a boolean test.

Use the same integer command binding in all branches of a find,
including a later cursor batch, then change the binding in new
commands. Reevaluate field comparisons after updates. Check the
atomic post-image, deletion count and remaining rows through both
wire and C calls. Restrict these selectors to simple collation and
total expressions. No branch evaluation order on errors is assumed.

The release tests for [CRUD expressions](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/query/expr/expr.js)
and [expression placement](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/query/expr/expr_valid_positions.js)
supply the negative cases. Reject `$expr` in an element match, an
upsert filter, a pull condition or an array filter. Check the command
error for atomic modification separately from the item error on
update. In an ordered three-item update or delete, a free variable
in the second filter produces code 17276 at index one. Count and
preserve the first mutation. Verify that neither later item changed
the collection.

### Comparing compound values

For a terminal field value `v`, let `C(v)` contain `v` and, if it is a
traversable array, each immediate member. Union these candidates across
the matching branches of a dotted path. An explicit final array index and
a value selected by `$elemMatch` supply a single whole value. Apply each
[range predicate](https://www.mongodb.com/docs/v8.0/reference/bson-type-comparison-order/#arrays)
to candidates in the operand's comparison bracket. One candidate per
predicate suffices. MinKey and MaxKey as operands admit every present BSON
type. The endpoint examples use present fields. For a null bound the
strict predicates have no matches. Inclusive predicates select exactly the
null equality matches, including absent fields. The numeric predicate rule
for NaN still applies.

Within an array compare the elements in sequence. Within a document
compare fields in insertion order by value type, then by field name,
then by value. Recurse and put the shorter sequence first when it is a
proper prefix. In particular, `[[4]]` is greater than `[5]` as a whole.
Its member `[4]` is less than `[5]`. The
[less-than](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/matcher/expression_leaf_test.cpp#L380-L390)
and [greater-than](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/matcher/expression_leaf_test.cpp#L603-L615)
matcher tests establish both outcomes. Put both bounds in the same
`$elemMatch` and no single member satisfies them.

For `$in` a single equality or pattern alternative suffices. Negate that
result for `$nin`. For `$all`, require a nonempty list with a witness for
each entry. Entries may reuse a candidate. An array literal can equal an
entire array or one member. Match a pattern against string or symbol
text, or against an identical stored pattern with the same flags. The
[pattern grammar](mongo80/patterns.py) remains bounded. For binary
operands preserve the raw bytes and subtype, including function data and
both UUID tags. For [old binary](https://bsonspec.org/spec.html), the
[outer length](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libbson/src/bson/bson.c#L746-L769)
counts four additional bytes for the inner int32 payload length.
Compare the outer lengths first. No conversion to a host UUID occurs.

[Aggregation comparisons](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/exec/document_value/document_value_test.cpp#L2510-L2570)
take both operands whole. Missing and Undefined tie between MinKey and
null. Symbol and string compare by the same UTF-8 bytes. Regex sorts
after timestamp by pattern then options. DBPointer falls between regex
and code. Scoped code follows plain code, before MaxKey. The examples
establish cross-type order here and leave the ordering of two distinct
DBPointers open. For each operand pair check the int32 sign of `$cmp`
and the six Boolean comparisons, with missing operands in either position.

The [fixtures](mongo80/comparison_cases.py) preserve the input order of
a [release array test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/array/array_comparison_correctness.js#L12-L59).
Its helper assigns to `resultSet` while assembling the expected array.
By the time the assertion runs, both arguments refer to that array.
Only the inputs and query forms are used here. For example, strict
`$gt: 2` selects IDs 1, 2, 7, 8, 10, 11, 14, 18, 19, 22 and 23 by
numeric bracketing and immediate membership. Check each ordered ID
list through find and pipeline matching, repeat selected predicates
with a named index, then read the original typed documents again.

### Published index keys

For the manual string and the [pinned BSON vectors](mongo80/hash_values.py)
the result of [`$toHashedIndexKey`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toHashedIndexKey/)
is an exact int64. Preserve each input type, document order and
binary subtype. The release examples cover equivalent numeric inputs,
signed extremes, double NaN, dates and timestamps, Boolean values,
arrays, documents and legacy types. The examples use the default
index settings. The [programs](mongo80/hashed_cases.py) include
C cursor batches and a separate relational check for equivalent
fractional inputs. Other values have no general prediction here.

### Writing numeric paths

The [modifier model](mongo80/write_paths.py) resolves one address
at a time. In a document, use the exact key even if it consists of
digits. In an array, a canonical nonnegative integer selects a
zero-based position. Missing parents created by `$set` are documents.
An offset past the end of an existing array extends it with null
padding. When more components remain, the new member starts as a
document. For example, setting `a.2.b` to 2 transforms
`{a: [{b: 0}]}` into `{a: [{b: 0}, null, {b: 2}]}`. For
`{a: {b: 0}}` the result is `{a: {b: 0, "2": {b: 2}}}`.
These are [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/update/set_node_test.cpp#L648-L681).
The executable examples bound padding to 1,024 new holes for
resource use. This number does not specify a server limit.

Setting a child of a scalar or using a field name at an array
fails with PathNotViable (28). An ordinary `$unset` leaves a
nonexistent path unchanged. At an array position it assigns null
without shortening the array. The unchanged-document rule predicts
a zero modified count for a second clear of the same array element.
This is a testable inference. The [manual](https://www.mongodb.com/docs/v8.0/reference/command/update/#mongodb-data-update.nModified)
describes matched and modified counts and the release examples
cover setting an identical value and clearing an existing non-null
element. They do not specify the count for an already-null slot.
Keep that case separate from an absent position, an existing null
document field and an assignment of null to the same value. The
last read uses a literal collection name and no previous result.
Check it even after a decoded count comparison fails.

The separate address count follows the [release unset examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/unset/unset2.js#L11-L19)
and the [unit test for an array clear](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/update/unset_node_test.cpp#L216-L233).
For one ordinary unset path per statement, count a document once
if traversal ends at an existing field or in-bounds array member.
Missing parents and missing members contribute zero. This differs
from counting changed documents only on an existing null array member.
Compare the two inferences on the same command result and on the C
helper reply with its command event. Five multi-update groups include
mixed objects, arrays, scalar parents and missing addresses. Recheck
the full documents sorted by identifier in every group. Neither count
changes the predicted state.

For an [ordinary index](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/indexu.js#L13-L89)
a component can name both an existing offset and a field of an
immediate document member. Detect the ambiguity even if it is in
the middle of a key and the selected member lacks a later field.
An out-of-bounds position cannot cause such a collision. Distinguish
`"00"` and `"-1"` from array offsets.

Reject a build with code 16746 and omit its index from the catalog.
Under an existing index, check each proposed row before committing.
An ordered insert retains the successful prefix. Insert and update
return item errors. A failed findAndModify is a command error.
The [programs](mongo80/write_path_cases.py) check catalog contents,
full foreground validation, ordered reads, subsequent writes and
the C error and reply channels. The [update regression](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/update/update_numeric_field_name.js#L9-L28)
requires the index to survive both rejected paths. Only ordinary
single-field numeric indexes are in this check.

### Projecting nested fields

Compile a [projection](mongo80/project_paths.py) into a tree with one
field per edge, before reading any input. Expand top-level dotted keys
and nested documents into the same tree. An existing leaf cannot
have children (31249). A new leaf cannot replace an existing branch
or duplicate a leaf (31250). Check both orders on matching and empty
inputs. The [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/bugs/server6177.js#L10-L13)
distinguish these codes. The [general conflict test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/project/projection_conflicts.js#L9-L16)
accepts either. Keep this distinction visible when checking a more
specific prediction.

For an array at a branch, apply that same branch to each element,
recursing through nested arrays. Preserve empty arrays. In a
[projection](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/project/#array-index)
a numeric component always names a field. In particular, including
`a.2` from `a: [0, 1, 2]` produces an empty array.

| Operation | Present document | Scalar or missing branch |
|---|---|---|
| Include | Keep named descendants, even if the resulting document is empty | Omit |
| Exclude or unset | Keep unrelated fields and remove excluded leaves | Leave unchanged |
| Compute a descendant | Build a document from selected and computed fields | Start with an empty document |
| Set or add a descendant | Overwrite selected leaves and retain siblings | Start with an empty document |

Retain the identifier unless explicitly excluded or projected more
narrowly. Evaluate expressions against the original input of the
stage. The next stage sees the previous output. Omit a leaf when
its expression yields a missing value, including `$$REMOVE`. Existing
fields retain their order. Append new siblings in specification order.
An assigned constant preserves existing arrays on the way to the
leaf, replacing scalar members with the required subdocuments.

The [programs](mongo80/project_cases.py) cover raw commands and
batched C cursors, named multikey hints, pipeline updates and the
before and after images of findAndModify. They use simple collation.
Combinations with positional or slice projections still have their
separate, narrower domain. Covered plans involving missing index
keys and projections mixing nested syntax with dots inside a nested
object are outside these cases.

### Array sort keys

The [sort key model](mongo80/sort_keys.py) associates each candidate
with a sequence of array locations and offsets. Combine candidates
only when their common locations use the same offsets. If two
choices require independent arrays in the same document branch,
reject with BadValue or CannotIndexParallelArrays as in the
[parallel array tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/sort/sort_dotted_paths_parallel_arrays.js#L15-L43).
Different documents can expand different paths. Only documents that
survive the filter participate.

Choose the lexicographically first consistent tuple under all sort
directions. For a single array field, this gives the minimum for
ascending and maximum for descending order, including elements that
do not satisfy the [filter](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sort/#filter-and-sort-by-an-array-field).
An empty terminal array sorts with undefined before null. Missing
descendants of empty arrays sort with null. Compare nested arrays
lexicographically. Compare whole documents in stored field order
using each value's type, field name and then recursive value.
An explicit array position selects the entire member before any
further traversal. Exclude ambiguous numeric index paths where a
document in that array also has the chosen numeric field name.

The [programs](mongo80/sort_cases.py) use simple collation and an
explicit identifier suffix. Require the same total order for find and
aggregation, a prefix after a limit, and complete results across
C cursor batches. Repeat selected reads with a named index hint.

### Numeric comparisons

Use the exact [numeric order](mongo80/numeric_order.py) for scalar
comparisons. Integer width, decimal scale and the sign of zero do
not break ties. Keep the full mathematical value of each binary64
operand. The 15-digit arithmetic conversion would change comparisons.
The double 0.1 exceeds decimal 0.1, while the double 0.3 is less than
decimal 0.3. Decimal 5.01 and 5.0100 match the same records and the
nearby double matches a distinct record in the [release checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/double_decimal_compare.js#L11-L34).
Check exact integers beyond the double significand and nonzero
subnormals at each format's smallest positive exponent.

All covered NaNs form one class below other numeric values for
sorting and expression comparison. A [query bound](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/nan.js#L25-L103)
uses a different rule. A strict comparison with NaN never matches.
An inclusive comparison involving NaN requires NaN on both sides.
Equality includes double and decimal NaNs. Signed infinities compare
equal between the two floating types when their signs agree.

Run each [selection](mongo80/numeric_order_cases.py) twice. First
use a natural scan, then create an ascending index and name it in
the hint. Require the complete original typed documents and a unique
integer suffix on every sort. On a unique index, equal numeric keys
violate the constraint even across different encodings. A duplicate
at build time fails the command. A subsequent insert proves that the
failed build left no constraint. After a successful build check the
write error and the ordered stop separately. Compare all surviving
rows. The C driver checks filters, sorted cursor batches, and the
seven expression relations over the same scalar domain.

### Decimal128

The [decimal value model](mongo80/decimal128.py) keeps the full unsigned
128-bit payload of BSON type 19. Transmit its 16 bytes least significant
first. Require byte equality through storage, journal recovery, C command
monitoring and cursor reads. Numeric equivalence alone loses the exponent
of a zero or the precision of a value such as `2.50`.

For ordinary finite encodings, the coefficient occupies the low 113 bits,
the next 14 encode the exponent biased by 6,176 and the high bit records
the sign. Require at most 34 coefficient digits and an exponent from
−6,176 through 6,111. When necessary, discard only trailing zero digits
or append zeros while shifting the exponent to preserve the exact value.
Bound text input to 32,768 characters. Use scientific notation when the
exponent is positive or the adjusted exponent is below −6. The [driver
specification](https://specifications.readthedocs.io/en/latest/bson-decimal128/decimal128/)
also defines textual forms for infinities and NaNs. Text can discard
payload or sign information. Preserve those original bits in BSON.
The typing rules include Decimal128 in both `decimal` and `number`.
See [numeric expressions](#numeric-expressions) for arithmetic.
See [numeric comparisons](#numeric-comparisons) for ordering and equivalence.

## State transitions

For the closed [query language](mongo80/query.py), ordinary field
restrictions are conjoined. The [selector](mongo80/predicate.py) keeps
terminal values, eligible array members and missing branches separate.
Comparisons apply BSON type bracketing with numeric equivalence.
Whole-document equality respects field order. Multiple bounds can match
different array elements unless an element predicate binds them together.
Query patterns include BSON regex objects, `$regex` with a string or
pattern, and `$in` with a list of patterns. Each uses the bounded
language below.

For a [dotted selector](mongo80/paths.py), traverse each document
member of an intervening array. A document with a missing field
supplies a missing branch even if a sibling has the field. Null
equality and membership include such a branch. An empty intermediate
array and a skipped scalar member supply no branch. This distinction
is tested with a [natural scan and a named index](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/dotted_path_in_null.js#L1-L19).
Existence requires a present terminal value, which can be an empty
array. Test ordinary terminal arrays as a whole and inspect their
immediate elements for scalar matches.

A numeric field name can also select a zero-based array position.
Keep both interpretations when both apply. Keep an array selected
by position intact. Use an explicit element predicate to inspect
members of that array. The [release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/match_numeric_components.js#L7-L109)
exercise one and two numeric components over 31 shapes. The
[histories](mongo80/path_cases.py) also check nested element matches,
negated patterns and numeric field names exceeding signed int64.

For an [aggregation field expression](https://www.mongodb.com/docs/v8.0/core/field-paths/),
map the remainder of a path over document members and collect results
in order. Omit missing branches, retain nulls and preserve each nested
array. Numeric components name fields, so reading `$$xs.1` from a
variable containing three scalar items yields an empty array. A missing
path outside an array remains missing. Check paths relative to the root
and to the input row. Mutation through an intervening array remains
separate from expression evaluation.

A multi-row ordered result needs an explicit sort with a unique final key.
A query window takes a suffix after skipping, then a bounded prefix, then
projects fields. Zero find limit means unbounded. Aggregation uses
left-to-right composition of the modeled stages. Distinct uses an
unordered set and count uses cardinality after the requested window.

The [bit-test predicates](mongo80/bitwise.py) use a finite set of bit
positions. Take the set bits of a nonnegative signed int64 mask or of a
little-endian binary mask. For a position array take each distinct
number directly, starting at zero. Use the [release parser bounds](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/matcher/expression_parser_leaf_test.cpp#L1274-L1388)
for a nonnegative int32 position, including the maximum. Check numeric
integrality exactly, including for a double or Decimal128. Reject a
wrong type, fractional value, nonfinite value or number outside the
corresponding range. A boolean is a separate type.

For a [numeric field](https://www.mongodb.com/docs/v8.0/reference/operator/query/bitsAllSet/)
require exact representation by a signed int64. A value that fails
this requirement cannot match. No rounding through binary64 is
permitted. Sign extend numeric fields. Zero extend binary fields.
Test payload bits starting at the low bit of the first byte, including
for binary subtypes 1 to 4. The subtype tag itself contributes no
bits. For subtype 2 the [release example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/bittest.js#L199-L220)
uses a byte string beginning with the four-byte length of the payload.
For a payload of length L and unsigned value N, the [BSON writer](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libbson/src/bson/bson.c#L746-L768)
gives the bit string with value L + 2³²N after the tag. Use that
reading for both fields and masks. The [binary accessor](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libbson/src/bson/bson-iter.c#L897-L914)
skips the inner length. Also predict the complete selection using N
alone on the same replies. With a single payload byte `80` in hex,
the two readings select positions {0, 39} and {7} respectively.

On each eligible value require every selected bit or at least one
selected bit to have the requested state. On an [empty set](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/matcher/expression_leaf_test.cpp#L1647-L1680)
the universal tests pass and the existential tests fail. An absent
field or empty array supplies no eligible value. Test the immediate
array members separately. One element must satisfy a whole mask.
For example, `[1, 2]` misses a request for both low bits to be set.
Separate conditions may select different elements unless grouped
inside `$elemMatch`. The [cases](mongo80/bit_cases.py) include
selectors on writes, sparse positions beyond 1023 and repeated
queries with different mask encodings.

Bitwise aggregation uses signed integers only. Preserve width, promoting
mixed widths to int64. Complement one operand. Fold AND from int32
negative one and OR or XOR from int32 zero. An explicit null with
otherwise valid operands propagates. Reject doubles and strings. Leave
missing operands and competing error precedence open.

For [array projections](mongo80/projection.py) use one existing array
and ordinary scalar inclusions or exclusions. The selector and sort
operate on the original row. Given one array condition `q`, let `i`
be the least index for which replacing that array by the singleton
at `i` still satisfies `q`. A terminal positional projection on `a`
returns `[a[i]]`. A different target array must have the same length.
Multiple array conditions and unequal lengths stay outside this profile.
An explicit element projection instead takes the first member satisfying
its own predicate. Omit the field on a miss. On a hit, return the
singleton after all other existing inclusions. The predicate orders only
that field. Slice a prefix or suffix by signed size. For the pair form,
clamp the signed offset to the array and take the requested positive
count. A nested slice keeps siblings in exclusion mode, including
slice alone. In inclusion mode it drops unselected siblings.

The [histories](mongo80/projection_cases.py) read the full stored state
after projecting original, modified and removed images. Reject conflicting
paths, an empty field name and mixed modes before changing a record.
Other rejections include two positional fields, a nonterminal position,
a positional slice and a text search in an element projection. The C
history checks the forwarded projection and the concatenated rows.
View restrictions have [separate witnesses](mongo80/views.py). Further
work includes computed fields, non-array inputs, compound projections,
positional writes returning images and precise server error codes.

[Write transitions](mongo80/writes.py) retain the invariant
`∀k ∈ dom(D). D[k]._id = k`.

- Insert fresh key `k` by extending D. A duplicate leaves D unchanged for
  that item. Report its zero-based position and error code 11000. Stop for
  ordered writes. Continue for independent unordered items. Exclude
  unordered conflicts between new items with the same key.
- For update, select rows in D. A single update requires a unique match
  or a deterministic sort when more than one row qualifies. Apply
  disjoint modifiers, a replacement, a simple [array or dotted change](mongo80/array_updates.py)
  or [filtered paths at multiple depths](#updates-through-arrays).
  A filtered positional update counts each changed document once. The
  successful count is matches plus inserted upserts. The modified count
  excludes no-ops and upserts. With an explicit equality on `_id` and
  upsert enabled, an empty selection creates the modified base document.
- Delete removes all matches at limit zero. At limit one, the history must
  pin a unique match or no match. Read back the resulting state. Write
  counts alone cannot prove the intended effect.
- A single `findAndModify` transition selects a unique row, updates or
  removes it, and returns the projected original or requested new image.
  A miss can insert an upsert with an explicit integer key. No concurrency
  or scheduling property is inferred from these sequential witnesses.

#### Updates through arrays

The [positional model](mongo80/filtered.py) applies to ordinary
`update` statements and atomic `findAndModify` updates. A path
starts at an existing top-level array. Each component is a field
name, `$[]` or a filtered positional marker. For each distinct
nonempty marker name, supply one predicate, which may contain several
conditions on that name. Order in the `arrayFilters` array does not
select the depth. The simple `$` operator has a separate first-match
rule for one direct equality.

For each selected document, start from its preimage. At array `A`,
`$[]` expands to every index. A marker `$[i]` expands to the indices
`k` for which the corresponding predicate holds on `{i: A[k]}`.
Use the statement's collation for direct equality in the finite French
profile. Repeat for each selected inner array. The manual gives
[examples at two depths](https://www.mongodb.com/docs/v8.0/reference/operator/update/positional-filtered/).
An empty selection at any depth contributes no changes below it.

Group the remaining paths by the actual child at this level before
applying any modifier. Recurse on siblings independently. Merge
different child fields even when two predicates selected the same
parent. Two assignments to one leaf in the same element conflict.
The [8.0.38 tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/update/update_arrayFilters.js#L551-L601)
distinguish disjoint outer selections, disjoint inner selections
and intersections. A single conflicting update preserves the entire
preimage, including elements visited before the conflict. Require
code 40 on the indexed item and zero counts. For `findAndModify`,
require command failure with that code and no returned image.

At a selected leaf apply the ordinary modifier. Unsetting an array
slot writes null and keeps its index. Unsetting a child removes that
field. An array modifier acts on the selected inner array. To avoid
assuming order, the set-add cases finish with at most one element.
For insertion require an explicit integer key and direct array
equality. Start from those equality fields before applying any
insert-only changes. Count each matched document once, even if
several nested elements change. Compare nested BSON types to
distinguish a boolean from the integer with the same numeric value.

The [programs](mongo80/filtered_cases.py) check the final collection
on every branch. For time assignments, bind the date or timestamp by
row and path, including array indices. Check each value again on a
separate read. The C update helpers must put `arrayFilters` inside
the individual statement. The find and modify helper must forward it
as a command option and return the requested image. The tests also
check the server error and the write summary for a conflicting update.
The scope excludes mixed first-match and filtered traversal, arrays
requiring implicit creation and failures in the middle of a multi
update.

The [array filter rejections](mongo80/filter_constraints.py) use
a successful control, a single invalid statement or command and a
sorted readback. Test the BSON container and member type before the
filter expression. An object in place of the array is an intentional
type error in the option inventory. A string inside an array violates
the member constraint in the release declaration even though the
outer array has the documented type.

When decoding succeeds, test identifier spelling, duplicate, missing
and unused bindings, forbidden expressions, conflicting path kinds,
dynamic rename paths, an upsert without the required equality and
a pipeline update with filters. In an `update` envelope, distinguish
an error decoding the command from an error at statement zero.
An invalid `findAndModify` command returns a failed envelope. The
simple C database command must preserve this distinction, including
the numeric server error. The [release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/update/update_arrayFilters.js#L66-L81)
permits two codes for a field predicate with `$geoNear`. The code
in the C error must equal the one in that call's reply.

#### Time assignments and empty operands

For [current date assignments](mongo80/current_date.py), replace the
target of each assignment by a typed symbolic value. On a member with
a nondecreasing wall clock, bracket the write and first observation
between two `hello.localTime` dates. Each BSON date must lie in this
closed interval. A timestamp is a distinct positive BSON logical time.
No relationship between its ordinal and wall time is asserted. A later
read must reproduce each observed value, including dates and timestamps
in different rows. The [cases](mongo80/date_cases.py) use disjoint object
paths with absent fields or known replacements, including additions on
upsert. Capitalized type names must fail without partial effects.
The C cases check event options and returned values without clock bounds.

Apply each of the 15 documented empty operands singly to a matched row
on a one-member replica. Require a match with zero modifications and
preserve the data. Check the collection's sole insert in the local
oplog before and after the sequence, including timestamp identity.
Oplog evidence assumes an isolated namespace and no rollover during
the history. The filtered update programs cover dates and timestamps
on selected array elements. Reassignments to recent dates, clock
rollback and combinations with other modifiers remain open.

Given a stable small result sequence `V` and batch bound `b`, take the
prefix of size `min(b, |V|)`. If rows remain and the command did not
request a single batch, add a handle for the suffix to L. A live handle
binds a nonzero int64. A continuation consumes that suffix by the same
rule, preserving the concatenation of delivered and remaining rows.
Exhaustion or explicit single-batch closure returns int64 zero. Killing
an open cursor deletes it from L and adds its handle to X. Continuing a
killed cursor requires error 43. No live cursor can remain at the end
of a history. Cases exactly filling the final batch without explicit
closure are intentionally left open because a further fetch can be needed.

### Statement errors and ordinary command options

The [batch projection](mongo80/crud_options.py) models independent
[update](https://www.mongodb.com/docs/v8.0/reference/command/update/)
and [delete](https://www.mongodb.com/docs/v8.0/reference/command/delete/)
statements on an existing collection. Each equality selects a distinct
integer on the same field, which these assignments cannot change.
An attempted nonexistent index hint produces a write error with that
statement's original zero-based index. With `ordered` true or omitted,
execute only the prefix ending at the first error. With false, consider
every statement. Compute counts and the final state from successful
statements. Check the error array as a multiset. The code must be an
integer. Its exact value is open. Combined constraint failures and
overlapping writes are outside this projection.

Allow command variables inside delete expressions. A zero `maxTimeMS`
specifies unbounded operation time. Check comment acceptance and the
observable results for name and key-pattern hints. These checks do
not establish plan selection, log visibility or timeout enforcement.

For collection update, replacement and delete helpers, [libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L1453-L1471)
places the hint in the statement. The command contains nonempty
`let` bindings and a supplied comment. Check placement, application
counts and subsequent reads for both forms of the primary index hint.

## Aggregation

The [pipeline](mongo80/aggregation.py) carries an orderedness flag. A
sort establishes order with a unique suffix. Projection and selection
preserve it. The [group transition](mongo80/accumulators.py) partitions
the stream by evaluated key and applies each accumulator to the members
of that partition. A group loses order between partitions even when a
preceding sort defines the sequence of values inside each partition.
Require defined order for positional folds. Match unordered final groups
in a single batch, including within-group sets. Reject ambiguous windows,
frequency ties and pagination of unordered groups from this domain.

For [numeric accumulation](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sum/),
consider only numeric operands. Preserve BSON widths and widen int32
overflow to int64 and int64 overflow to double. For decimal and double
operands apply the [numeric reduction bounds](#numeric-reductions).
With no numeric inputs, sum is zero and average is null. Distinguish an
empty input stream, where [the count stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/count/)
produces no document, from a group of documents with no numeric inputs.
Cancellation across overflow, general non-finite inputs and capacity
limits remain open.

Each [reshaping stage](mongo80/reshape.py) reads its entire input row
before it publishes the next row. The [expression evaluator](mongo80/expressions.py)
distinguishes missing from null. A constructed array uses null for a
missing field path. A projected `$$REMOVE` omits the field.
[Command variables](https://www.mongodb.com/docs/v8.0/reference/command/aggregate/)
are constant across rows. A nested [let expression](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/let/)
evaluates its assignments in the outer scope. Its body sees the new
bindings. For [rand](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/rand/)
check the type and bounds of one projected value. Repeated evaluation,
distribution and statistical properties remain open.

An [update pipeline](https://www.mongodb.com/docs/v8.0/reference/command/update/)
is a sequence of document transformations using the six permitted stages.
Each invocation starts from one matching row. Expressions see the latest
stage input and command bindings. The selected examples preserve the
integer identifier and exclude array filters. Compare the final image to
the original exactly once when computing the modified count. Apply the same
transformation to bulk operations and `findAndModify` with their respective
result rules. The checker distinguishes an omitted option from a present
option with an invalid value, even where omission and false are equivalent.

### Scalar conversions

The [conversion model](mongo80/conversions.py) dispatches by name,
numeric BSON identifier or documented shorthand. Evaluate a named
conversion's target in the row environment. Null and missing inputs
select `onNull`, defaulting to null. A defined conversion failure
selects `onError` or stops the command. Evaluate a selected fallback
in the same row. Inputs outside the defined domain have no prediction,
including when an error fallback exists.

Truncate finite decimal fractions toward zero before checking signed
32-bit or 64-bit range. For double to int32, apply the closed range
to the original value, then truncate toward zero. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L1593-L1625)
exercise the nearest doubles outside both endpoints. Verify code 241
and explicit fallback values. Apply the manual's truncation-first
reading independently to these inputs. Integer text requires a
base-ten integer, so a trailing decimal point and fraction fail.
Numeric zeros become false. Strings, including empty strings and
`"false"`, and empty arrays or documents become true. ObjectId text
uses exactly 24 hexadecimal digits. Date-to-number conversion uses
milliseconds.

#### Finite floating point conversions

Convert BSON integers and date milliseconds to an exact signed
integer. For Decimal128 and decimal text, retain the coefficient
and power of ten as a ratio. For a normal binary64 result, choose
the exponent by comparing the ratio with powers of two. Divide at
the unit of the last place and compare twice the remainder with
the divisor. Round up if larger or if equal with an odd quotient.
Check for a carry into the next exponent. The [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L1396-L1475)
cover lossy conversion, both overflow signs and dates. Check the
type even when rounding yields an integer.

For conversion to Decimal128, preserve existing decimal bits.
Represent integral inputs exactly. Round finite nonzero doubles
to fifteen decimal digits from the stored fraction, including
trailing zeros. The [manual example](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toDecimal/)
and [release decimal tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/platform/decimal128_test.cpp#L127-L205)
anchor this release profile. Compare the decimal sign, coefficient
and exponent. For decimal text retain the input exponent where
representable. [Aggregation](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L3100-L3165)
accepts inexact decimal text. Both published examples discard a
low final digit. For 35 significant digits compare two extensions
from the [release rounding tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/platform/decimal128_test.cpp#L1218-L1309).
Predict nearest with ties to even and separately truncate toward
zero. Test the two signs independently. Use below-half and even-tie
controls, an odd tie, a digit above half and a carry. Score all
three target spellings on each wire reply and each C cursor.
The applicable mode is an inference in both readings.
The [driver constructor](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-decimal128/decimal128.md#L56-L99)
requires exact string conversion.

For both floating point targets use a complete ASCII significand
with one or more digits, an optional sign, at most one point and
an optional `e` or `E` with signed or unsigned exponent digits.
Limit this domain to 96 bytes and absolute exponent at most 9999.
The [paired cases](mongo80/conversion_cases.py) check malformed
text, overflow and underflow, with ConversionFailure (241) or
the selected fallback. Accept exact decimal subnormal text through
`1E-6176`. Reject inexact decimal underflow and nonzero text below
half the minimum binary64 subnormal. Leave the remaining binary64
subnormal boundary, Decimal128 to double underflow, double zero to
decimal quantum and unlisted special spellings open.

#### Infinity and NaN

Use positive and negative infinity, quiet NaN and both decimal NaN
signs. The [8.0.38 conversion tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L1085-L1156)
require true for all these numbers. Check the following results
with both shorthand and explicit converters.

| Target | Result |
| --- | --- |
| Double, Decimal128 | Preserve the sign of infinity. Preserve a decimal NaN's bits on identity. Converting either decimal NaN to double requires a double NaN. |
| String | Return exactly `Infinity`, `-Infinity` or `NaN`. |
| Int, long, date | Report ConversionFailure (241) or evaluate the specified `onError`. Only null and missing operands use `onNull`. |

Exercise both integer widths and dates on one input per failed
command. The successful control has the same source type. Require
the failed command's code again on the C error, then read the
original documents.

For the two floating point targets the [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L2754-L2802)
accept whole ASCII `inf`, `infinity` and `nan` tokens, including
mixed case and an optional leading sign. A [negative NaN token](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L3027-L3061)
sets the sign on the decimal result. Keep the BSON text parser's
own contract separate. The manuals for [double](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toDouble/)
and [decimal](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toDecimal/)
require base-ten input. Score the narrower interpretation on the same
two projections by predicting the explicit error fallback for every
token. Check the stored input on both paths.

### Binary conversions

[Binary rules](mongo80/binary_conversion.py) use generic subtype 0 by
default and subtype 4 for standard UUIDs. Compare the sixteen payload
bytes in [standard order](https://specifications.readthedocs.io/en/latest/bson-binary-uuid/uuid/).
Use the [release vectors](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/convert_bindata.js#L44-L119)
to distinguish standard padded base64 from unpadded base64url. For
the [URL alphabet](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/util/base64_test.cpp#L54-L90)
check the empty string, all three lengths modulo three and both
substitutions. Reject plus, slash and lengths congruent to one modulo
four. Decode mixed-case hex pairs and emit two uppercase digits per
byte. Preserve embedded zeros in UTF-8. An incomplete UTF-8 sequence
in binary invokes `onError` or fails with code 241. No replacement
character is inserted.

With `$toString` or explicit `format: "auto"`, generic bytes produce
base64 and UUIDs produce hyphenated hexadecimal text. The
[manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/convert/)
lists five format names. Score rejection under an exhaustive reading
separately on each `auto` request. Explicit base64 on a UUID returns
the encoded bytes. Omitting the format from a full binary-to-string
conversion fails with [code 4341115](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_convert_test.cpp#L969-L991).

For 16-byte binary input the [release assertions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/convert_bindata.js#L121-L166)
use the requested subtype. Check 0 and 4 in both directions with
and without a format, plus 4 to 255 and 255 to 0 without a format.
Score the manual's 8.0 subtype-preservation claim independently on
each changed subtype.

For conversion from base64 to binary use these
[target restrictions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/convert_bindata_restricted_subtypes.js#L14-L291).
All denials have a successful control and a readback of the input.

| Target or input | Required result |
| --- | --- |
| String subtype, fractional double, integer outside 0 to 255 | 4341108, 4341106, 4341107 respectively |
| Subtypes 2 and 6 | 13016800 and 13016801 respectively |
| Subtype 7 from a constant, field, constant sum or field sum | 12910300 |
| Subtypes 3 and 5 | Preserve exactly 16 bytes with the requested tag. Reject other lengths with 13016802. |

The [UUID shorthand](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toUUID/)
calls non-string inputs errors and defines an equivalent conversion.
The conversion applies its default null handling before ordinary type
checking. Require a present null for both explicit null and a missing
field. Test the general non-string error claim separately on explicit
null. Leave UUID byte-order transformations, padded base64url input,
noncanonical trailing bits and unlisted subtype pairs outside this domain.

### Calendar fields and logical time

The [calendar model](mongo80/calendar.py) uses signed integer milliseconds.
Floor division splits a moment into a day and a nonnegative remainder,
including before the epoch. The number of days before year `Y` is
`365n + floor(n/4) - floor(n/100) + floor(n/400)` with `n = Y - 1`.
Use four-digit years 1 to 9999. Apply an optional fixed offset in minutes
before extracting fields. Sunday begins week 1 on the first Sunday of
the calendar year. The preceding days belong to week 0. ISO week 1
begins on Monday and contains January 4. The ISO week
year can therefore differ from the calendar year. Match integer calendar
components at either BSON integer width. These observations cannot feed
later operations that require a particular width.

For a BSON timestamp, extract unsigned seconds and ordinal separately
as 64-bit integers. Only seconds affect the date. The
[ObjectId specification](https://specifications.readthedocs.io/en/latest/bson-objectid/objectid/)
defines an unsigned big-endian four-byte timestamp. Use it in both
date conversion and component extraction, up to 2106. Source extraction
checks all four time cases in libbson against this rule. The
[local time programs](mongo80/bson_time.py) parse the hex strings,
compare all twelve bytes, render them and check the returned seconds
through the real public C functions with 64-bit `time_t`. Run the
same boundary instants as BSON dates and logical timestamps in separate
aggregation controls. Keep the unsigned requirement on ObjectId input
and on the monitored C cursor.

#### ObjectId seconds in server expressions

The [8.0.38 deserialization test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/bson/oid_test.cpp#L115-L138)
interprets the leading bytes `de ad be ef` as −559,038,737 seconds.
The [driver rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-objectid/objectid.md#L37-L45)
requires 3,735,928,559. Test the release's exact twelve bytes locally
through libbson with that unsigned value. Preserve the unsigned
expectation for aggregation. The [release expression suite](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/object_ids_for_date_expressions.js#L13-L43)
compares ObjectIds with equivalent dates but does not cross 2038.
Apply that equivalence a second time with the signed interpretation.
The extension to high-bit expression inputs remains an inference.

The [signed-seconds comparison](mongo80/objectid_seconds.py) changes
only the equivalent date in the evaluator. Both predicates read the
same reply. They cover the original conversion, calendar and date
arithmetic cases and the monitored conversion cursor. Six additional
projections use nine instants and two suffixes at each instant.
Include the second on either side of the high-bit transition, the
release value and the maximum. Compare conversion, UTC and offset
parts, ISO formatting, second counts and day boundaries alongside
both concrete dates and a logical timestamp. The C path uses two
continuations. Every additional history ends with a separate check
of the original documents.

The [date conversion](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toDate/)
accepts signed long milliseconds, truncated fractional milliseconds,
and a subset of ISO dates with explicit time offsets or UTC. Calendar
parts reject bare strings. The UTC string representation has three
fractional digits. Leap seconds and broader input grammars remain open.

### Date construction, parts and text

The [date forms model](mongo80/date_forms.py) accepts exactly one of
two field families. Require a year in 1 through 9999. For calendar
dates, normalize month minus one by Euclidean division by twelve and
take the first day of that month as the origin. For ISO dates take
the Monday of week one plus seven times week minus one. Add the day
minus one and the clock components in milliseconds. Subtract the
local offset to obtain UTC. This permits carries in both directions.
Bound each non-year component to magnitude 10,000. Extraction returns
exactly three fields of the selected family and four clock fields.

The [format table](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateToString/)
defines the substitutions. Follow the manual's linked example for
capitalized English month names and decimal offset minutes without a
leading plus. The standard layout includes milliseconds and a final
`Z` in UTC. For the New York example months of January 1975, January
2017 and February 2017 apply an offset of minus five hours.

The [parser](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateFromString/)
accepts fixed ISO layouts, day or month first with dashes and a
four-digit year, and lowercase three-letter English month names
followed by a day and year. Reject a second zone with a Zulu time.
A malformed five-digit year exercises the parse fallback. Missing and
null inputs use a separate fallback. Keep unmodeled layouts outside
the grammar even when a fallback is provided. Other named zones and
historical transitions need independent rules.

The [date input grammar](mongo80/date_parser.py) treats
[format specifiers](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateFromString/#format-specifiers)
as fields separated by literal text. A pair of percent characters
consumes one percent. Match the whole ASCII input. Use at most 96
layout characters and 128 input characters in this model. Require
distinct fields, an unambiguous date family and a complete clock if
present. Match English full and three-letter month names without
regard to case. The [release tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string.js#L17-L68)
permit one to three fractional digits. Pad on the right to milliseconds.
The unformatted cases include an alternate dot before the seconds,
numeric offsets, GMT-prefixed offsets and the fixed
[abbreviations](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string.js#L405-L425)
in the release examples. For a signed offset `%z` convert hours and
minutes to minutes. For `%Z` use the signed minute count directly.
Subtract that displacement from the local representation.

#### Time zone names and timestamp suffixes

The [zone histories](mongo80/zone_arguments.py) place a literal
`timezone` option on 21 operators. Use the same instant and
preserve the `Z` suffix control. The [date input manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateFromString/)
explicitly permits the name `Z`. The other pages give an Olson
identifier or a signed UTC offset. Check the former as an alias
only on the input operator and use the narrower grammar elsewhere.
As a second interpretation, check the narrower grammar on the
input operator and the alias on each other operator. The narrower
prediction is an inference from the listed forms and the
[unknown-name tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/datetime/date_time_support_test.cpp#L101-L120).
Those tests do not specify the one-letter case directly.

Check all fifteen named or numeric invalid examples on every
operator. Require code 40485 even with a conversion fallback on
date input. Verify nine ordinary options separately, including
both signs of the offset and a negative subhour displacement.
The monitored C command checks both the failed reply and the
error on the same call. Read back all inputs. These rules cover
the enumerated zones only.

Run `--suite zone-arguments` to exercise the literal and field
forms of these options. The [field examples](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string.js#L270-L302)
require evaluating the option on each row. For each operator read
a nested field on three documents. Rotate the valid arguments across
the documents within one projection. Use a shared UTC field as a
reference. For each invalid name or offset put it on only the middle
row between two UTC values and require a command error. Do the same
for the separate Z interpretation. Verify each path in the C command
and check every original argument in the final read.

#### Input and output format directives

For each of `b B d G H j L m M S u U V w Y z Z %` exercise a
percent-prefixed output token, a deliberately mismatched input
and a complete date using that field. Run the same examples with
literal formats and with the layout read from a document. A mismatch
after format validation returns the requested fallback. For the
invalid token `%x` require 18536 and for an unmatched final percent
require 18535, including after an escaped percent. An input fallback
does not catch either syntax error.

Use 1 January 2017 for the Sunday boundary. Its Sunday weekday is
zero on input and one on output in the two manual tables. ISO week
52 of 2016 ends that day. Keep the input table as primary. Check
separately whether `%U` and `%w` produce the unknown-directive
error even before attempting conversion. The complete Sunday example
uses both directives together. Isolated mismatch cases test each
one independently. Check the C command, return, reply and error
on each call and read the original rows back after each sequence.

#### Calendar input fields

For `%G`, `%V` and `%u` use the Monday of ISO week one, a one-based
week in 1 through 53 and a one-based weekday in 1 through 7. Start at
week one and weekday one if omitted. For `%Y`, `%U` and `%w` measure
weeks from the first Sunday. Week zero precedes it. The input table
uses zero for Sunday, distinct from the output table. Include only
tuples landing within the stated calendar year. To isolate recognition
of each specifier, keep the date incomplete and append `%U` or `%w`
to a calendar layout. A recognized field preserves the conversion
fallback. A syntax error violates that prediction. Independently
check the release test's year-only inputs `201` and `20i7` under `%Y`.
Use a separate width test with the complete dates `0201-07-04` and
`201-07-04`. Only the padded year satisfies the table's four digits.

The [calendar input controls](mongo80/calendar_input.py) place
the year first, between the month and day, or last. Use twelve
years with one to four digits. Alongside the direct answer check
the padded date, the same digits as an ISO week year and a date
missing its day. The [release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/date_from_string.js#L521-L559)
permit a short month and a short ISO year. Extending this to
calendar years is a separate prediction for complete dates.

The [timezone rule](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateFromString/)
prohibits a timezone option on text ending in `Z`. Require the
conversion fallback for that combination. Verify the date with
each indication in isolation. Compare the three zero-offset names
and both signs in three numeric formats with an inference that an
equivalent explicit offset preserves the instant. Include nonzero
offsets as controls. Only zero offsets have a second prediction.
On both the raw and monitored C requests, keep the fallback value,
instant and adjusted local time distinct. Read back all inputs.

The [ordinal unit test](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/datetime/date_time_support_test.cpp#L1042-L1051)
and [aggregation test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string.js#L553-L560)
use January 1 plus `j` days for input `%j`. The manual lists the day
of year as 001 through 366. Limit this comparison to 001 through
365 in both leap and ordinary years. In a separate predicate use January 1 plus
`j - 1` days for those same documents. Require exact BSON dates in
both comparisons. The output field retains one-based numbering.

Check the [fallback ordering](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string_on_error.js#L29-L176)
with field paths. A missing, null or undefined date string selects
`onNull`, defaulting to null. A non-string number, array or object
selects `onError` even with null option values. With string input a
supplied nullish zone or format yields null before parsing. A missing
`onError` path omits the projected result. Keep invalid format syntax,
such as `%n`, distinct from a conversion failure. The fallback cannot
catch the syntax error. Unmodeled calendar dates and formats still
suspend prediction.

### Date arithmetic and boundaries

The [arithmetic model](mongo80/date_math.py) converts a date, timestamp
or ObjectId to epoch milliseconds. Addition and subtraction move by
a signed whole number of units. Limit the magnitude to 10,000 here.
Test integrality of decimals with an exact ratio. For a month, quarter
or year, displace the local month index in one operation and clamp the
day to the destination month's length. Preserve the local clock.
In the [New York spring example](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateAdd/),
one local day spans 23 hours. Moving by 24 hours always spans 86,400
seconds. Scope this rule to the example hours on March 13 and 14, 2021.

For an input of `t` milliseconds use `q = floor(t / 1000)` and
`r = t - 1000q`. Whole-unit shifts of a second or more change the
seconds and preserve `r`. At one millisecond before the epoch, adding
a second must yield 999 milliseconds. The release cases show
[pre-epoch decomposition](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/datetime/date_time_support_test.cpp#L422-L434)
and [second and millisecond additions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/datetime/date_time_support_test.cpp#L2934-L2962).
Check zero displacement, whole-second inputs and a displacement
of 1,000 milliseconds separately. The libbson append and iterator
checks cover the same negative values and the signed int64 limits.
The raw and C cursor checks retain the exact signed date predictions.

#### Subsecond displacement

Run the [component schedules](mongo80/epoch_controls.py) with
`--suite epoch-parts`. For each date record its signed millisecond
count, the start of the UTC second, the calendar millisecond and
the signed remainder modulo 1,000. The [calendar component](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/millisecond/)
ranges from 0 through 999. The [remainder](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/mod/#negative-dividend)
has the dividend's sign. In binary date addition or subtraction a
known integral component has the same displacement at either integer
width. No width is inferred for an expression with a numeric result.

For each of the two date shift operators take amounts −1, 0 and 1
with each unit in UTC and at +04:45. For units of at least one second
shift both the original date and its aligned second. Add each of the
two components separately to that aligned result. Require the direct
shift to equal the calendar reconstruction. A second predicate tests
the signed reconstruction while retaining every other output field.
The two predictions differ by 1,000 milliseconds exactly for negative
nonintegral seconds. The signed composition is an inference for
diagnosis. The manual documents the components independently.
For millisecond shifts compare against elapsed arithmetic directly.
On both paths check all 42 rows in order, then read the original
collection independently of any result comparisons.

For fixed offsets and UTC, number aligned units in local time.
Subtract the start index from the end index to count boundaries,
including a transition across midnight in a single millisecond.
For a [truncation](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateTrunc/)
of width `b`, take index `b * floor(index / b)` and return its
starting instant. Index zero begins on January 1, 2000 for non-week
units. For weeks use the first selected weekday on or after that date.
An omitted weekday defaults to Sunday. A supplied expression resolving
to missing or null gives a null result for weeks. Ignore it for other
truncations. Multi-unit bins are scoped to UTC and positive integer
sizes up to 1,000. Milliseconds appear in differences and displacements.
The truncation unit list stops at seconds.

### UTF-8 strings and BSON lengths

The [text model](mongo80/text_units.py) treats a valid string as a
sequence of Unicode scalar values and separately as its UTF-8 byte
sequence. It does no normalization. A combining mark and a four-byte
supplementary character each contribute one code point. Lengths include
embedded zero bytes. For [byte slices](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/substrBytes/)
validate both endpoints before decoding, including an empty slice.
Code-point slices cannot split a scalar. Check separate errors for a
non-numeric, fractional or negative index or count. The [byte tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/bugs/substr.js#L27-L76)
discard fractional components and use the remaining bytes for negative
integral lengths. Apply the byte constraint on negative starts to the
ASCII alias `$substr` and test the old empty-string prediction separately.
Both [date cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_test.cpp#L2423-L2430)
use the UTC rendering of date zero. Check decimal rendering of integers
in both units. The code-point case extends the explicit integer byte
test by inference. Keep the manual's scalar rejection as an independent
check, and require rejection of arrays and objects.

Search a bounded interval for the first complete nonempty substring.
Return an absolute position in the specified units or `-1`. Missing
or null haystacks yield null. For substring extraction they yield an
empty string. For string lengths they are errors. A numeric haystack
or a null needle is an error. The
[`$indexOfBytes` behavior and negative-start example](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/indexOfBytes/#behavior)
disagree. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/indexof_bytes.js#L72-L88)
require an error for a negative start or end. Check code 40097 and
retain the conflicting literal value of minus one as an independent
comparison. For an empty needle, let `n` be the length in the
requested units, `s` the start and `e` the end. Use `s` when
`s ≤ min(e, n)`, otherwise return `-1`. The published
[byte](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/indexof_bytes.js#L178-L186)
and [code-point](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/indexof_codepoints.js#L188-L200)
examples cover an empty input and an interior start. The byte test
also covers the final boundary. Check the extension to code points
and zero-width ranges in dedicated histories. For starts in range,
the [slice equivalence](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/indexof_codepoints.js#L25-L44)
supports that prediction. A slice of length zero gives the empty
string. Finding an empty string there gives relative offset 0 and
absolute offset `s`. Project the slice and both offsets separately,
including a combining mark, a supplementary character and a NUL.

Also check the inference from [exclusive end positions](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/indexof_codepoints.js#L169-L175).
On a nonempty string require an actual code point at the start of
the match, so `s < min(e, n)`. Retain 0 for an empty input with a
zero start. Score this second prediction for the final position
and equal bounds at 0 and 1, on the same raw and C cursor results.
Neither inference is an explicit ruling on those three boundaries.
Both keep the byte search rules unchanged.

On an unbounded search, missing, undefined and null inputs return null
even with a non-string needle. Otherwise reject a non-string haystack
or needle with 40091 and 40092 respectively for bytes, 40093 and
40094 for code points. A text or fractional bound gives 40096 and
a negative bound gives 40097. Include integral double and int64
bounds in range and search through embedded null characters.

Compute [document length](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bsonSize/)
recursively from a five-byte envelope plus a tag, terminated UTF-8
field name and payload per element. Arrays are documents with decimal
index keys. A string payload includes its length and terminator, and a
generic binary payload includes its length and subtype. Neither overhead
contributes to [content size](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/binarySize/).
Both operators propagate explicit null. The [length calculation](mongo80/statistics.py)
is independent of the adapter's encoder. Storage statistics retain
their flat-document restriction.

### String transformations

In [this domain](mongo80/text_transform.py) concatenation propagates
null and absence. [Split](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/split/)
returns null for a null or missing operand paired with a string in
the [release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/split.js#L36-L78).
Score the two-string rule separately for explicit null. Check codes
40085 and 40086 for integer operands and 40087 for an empty delimiter.
Cut at every nonoverlapping occurrence of a nonempty delimiter,
preserving empty parts. Case conversion accepts
ASCII strings and maps null to the empty string. Case-insensitive
ordering covers ASCII words. Literal replacement consumes the first
or all exact occurrences of a nonempty search string, without case
folding, accent removal or normalization. Keep this rule under a French
strength-one collation. The [release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/expression_replace_test.cpp#L141-L173)
also specify empty searches. Replace the first empty match by
prepending the replacement. For all matches on an ASCII input,
insert one copy before each character and one at the end. Do not
scan the newly inserted text.

The release examples leave the multibyte empty search unspecified.
For `$replaceAll` infer one boundary per code point plus the end from
the manual's [matching rule](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/replaceAll/#-replaceall-and-unicode-normalization).
Independently score the reading that uses UTF-8 byte boundaries.
Use input with a unique final ASCII marker. For an input of `b` bytes
and `n` code points, inserting a replacement of `r` bytes predicts
`b + (n + 1) * r` bytes and a marker at offset `b - 1 + n * r`.
The other reading substitutes `b` for `n`. Check both byte lengths
(`$strLenBytes` and `$binarySize`) and the marker's `$indexOfBytes`
on the wire and through the C cursor. Only numbers leave the pipeline.
The original strings, including a combining mark and embedded zeros,
must survive the final readback under either result.

Require exactly three named arguments. A reference to an absent
field supplies an expression, including in the replacement position.
Check types before propagating null. For `$replaceOne` the
[release assertions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/replace_one.js#L119-L173)
require 51746 for an invalid input, 51745 for an invalid search
value and 51744 for an invalid replacement, in that order. For
`$replaceAll`, require a failed command on the same type errors.
In the remaining cases any null, missing or undefined operand
produces null. The [tests](mongo80/text_transform_cases.py) include
all 64 combinations of the three fields with these four states.

For [trim](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/trim/)
use the listed 20 Unicode scalar values. Supplying a character set
replaces that list. Strip the maximal prefix, suffix or both while
preserving the interior. From 8.0.22 the limit on the supplied set is
4,096 bytes according to the published diagnostic. Check the exact trimmed
string at the limit and [error 12066800](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/trim.js#L174-L178)
above it. Repeat for all three operators using sets of 4,096, 4,097
and 4,098 UTF-8 bytes. When the two units differ, check the prose
character-count interpretation separately.

### Regular expressions

The [model](mongo80/patterns.py) has no regex engine dependency. Bound a
pattern to 96 scalar values, an input to 256 and capture groups to eight.
Support printable literals, dot, start and end anchors, captures and
either one binary literal choice or one repeated alphanumeric group.
Expand repetitions in descending length. Retain the last participation
of a repeated group or null if absent. Require a nonempty match.
Scan left to right, restarting at the end of each match.

The first or all matching documents contain the exact matched text,
the [code point index](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/regexFindAll/)
and captures in opening-parenthesis order. On a miss the first-result
operator returns null, the list operator returns an empty list and
the test returns false. Match independently of collation. Options
admit ASCII case folding, per-line anchors, dot matching newlines and
ASCII extended patterns with whitespace and line comments. Reject
simultaneous flags on a BSON pattern and in expression options.
With an unflagged BSON pattern, evaluate any supplied options expression
against each row.
On the wire, preserve tag 11 and both terminated strings. The C
histories require the same types in command-started events.

The [whole-word replacement example](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/replaceOne/)
has a separate rule for a BSON boundary pattern over space-separated
ASCII words. The [release type checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/replace_one.js#L119-L138)
classify a non-string find operand as 51745. Require this error and
score the published first-word replacement separately on both constant
and conditional BSON patterns.
The all-occurrences operator requires a string or null search value
and rejects a BSON pattern. More general regex replacements, zero-length matches,
arbitrary PCRE2 patterns and Unicode case folding remain open.

### Array expressions

The [array evaluator](mongo80/array_expressions.py) extends the lexical
environment for each map and filter element. Reduction passes the
preceding value to the next element, returning the initial value on
empty input. Mapping and filtering preserve order. Sorting documents
requires unique tuples because
[`$sortArray`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sortArray/#sort-stability)
leaves tie order unspecified. Reverse affects the outer array only.

An [out-of-bounds element](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/arrayElemAt/#behavior)
omits a projected field. An undefined input array gives null.
Size requires an array even when the input field is absent. Guard a
size computation with a lazy conditional and an array type check.
Exercise signed slices, bounded positive and negative strides, nested
membership, first occurrence in a subrange, concatenation and zip
with short, long and padded output. The [histories](mongo80/array_cases.py)
separate invalid operand types and option restrictions from unmodeled
cases. They finish by reading the source. Large arrays, non-simple
collation, sort ties, mixed numeric ordering and error precedence
for multiple invalid expressions remain open.

### Set and boolean expressions

The [set evaluator](mongo80/set_expressions.py) uses typed BSON
equality on whole elements. It removes repeated values, treats each
nested array as one ordered element and checks the outer result as
an unordered collection with exact multiplicity. Nested set results
may feed another set operation or membership test. No positional
selection on an unordered result is modeled. Boolean conversions
use the [selector rules](#expressions-in-selectors). An empty
array satisfies universal quantification and fails existential
quantification. Mixed numeric representations of equivalent elements,
undefined set elements and evaluation order on errors remain open.

### Object expressions

The [object evaluator](mongo80/object_expressions.py) handles literal
dots and dollar prefixes in keys. Get accepts a field-name expression.
Set and unset require a constant name. Assignment of `$$REMOVE` removes
the key. The current object's top-level key-value pairs can be
represented as an array. Converting back accepts two-item arrays or
documents with `k` and `v`. Later duplicate keys replace earlier ones.
Merge ignores null documents, preserves null field values and uses
the last value for a repeated key. The accumulator requires a total
input order. The expression merges operands from a single row.

The [getField release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/expression_get_field.js#L198-L225)
distinguish explicit null from missing and boolean inputs. Require
omission for an absent key, a missing input, and an input evaluating to
a boolean, integer or string. Check the type alias `missing` on scalar
input. Test the [published null and rejection clauses](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/getField/#behavior)
separately. The [histories](mongo80/object_cases.py) include
separate controls for mutations, BSON type names, numeric type tests
and a C cursor. Error precedence, malformed pair encodings and the
remaining BSON types still need coverage.

### Numeric expressions

The [arithmetic evaluator](mongo80/arithmetic.py) handles ordered
pairs from int32, int64, double and Decimal128. For [addition](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/add/),
[subtraction](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/subtract/)
and [multiplication](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/multiply/),
use the wider type in that order. Promote integer overflow to the
next width. At floating limits check signed infinity in the same
type. [Division](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/divide/)
returns a double unless a decimal participates. Check both operand
orders, including values which fit in a narrower BSON type.

For binary decimal operations round to 34 significant digits using
nearest ties to even with decimal128 exponent limits. Preserve sign,
coefficient and exponent, including the quantum of zero. Convert
integers exactly. The release [double conversion tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/platform/decimal128_test.cpp#L127-L224)
use 15 significant digits for a finite nonzero double promoted to
decimal. Use a new arithmetic context for each operation. A user
decimal string must still pass the exact [input rules](#decimal128).
Test overflows separately from the smallest subnormal and a quotient
rounded to signed zero.

The [cases](mongo80/arithmetic_cases.py) issue 32 rows per operator
in two 4-by-4 type combinations. Replay the same inputs with
libmongoc in batches of seven. Check each projected result and
read back all inputs. A numeric dividend and zero divisor require
BadValue or 16608. A null dividend with zero divisor returns null.
For a type error allow only TypeMismatch or the operation's specific
[release alternative](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/bugs/server6240.js#L26-L43).
Adding two dates fails with 16612.

Add millisecond offsets from left to right. Round the subtotal
when the date enters the expression. Round each later offset before
adding it. For the ordered offsets 1.5, 1.6, 1.5, 1.5 the advances
are eight milliseconds with the date first, seven after the first two
offsets and six with the date last. A double half tie rounds away
from zero. A decimal half tie rounds to even in the [release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/add.js#L49-L73).
Subtracting a numeric interval uses the corresponding rounding.
Reject offset or result overflow with code 15. Subtracting two dates
returns a signed int64 difference in the bounded domain.

The [numeric evaluator](mongo80/numeric.py) applies the requested
place to the exact integer ratio of each stored double. Round to
nearest with ties to even or truncate toward zero. At one place,
double 0.05 rounds to 0.1 while decimal 0.05 rounds to 0.0. At two
places, double 4.56 truncates to 4.55 while decimal 4.56 stays 4.56.
For decimals use a private Decimal128 context and quantize to the
requested scale. Limit added zeros to the available 34 digits.
Check signed overflow into int64 and reject rounding beyond int64.
For ceiling and floor preserve the input type and use the indicated
direction on both sides of zero.
For [`$round`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/round/#definition)
and [`$trunc`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/trunc/#definition),
check the inclusive range `-20 <= place <= 100`. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/round_trunc.js#L49-L124)
exercise 100 and require 51083 at -21 and 101. Test both endpoints on
int32, int64 and exact double inputs. Also test a decimal place of
100 on a decimal operand. Score the manual's exclusive bounds independently.
The [position cases](mongo80/place_cases.py) distinguish a fractional
place, double or decimal NaN, a nonnumeric operand, a binary place,
too many arguments and a null or absent place. For ambiguous codes
use the specific pairs in the [release error groups](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/sbe_assert_error_override.js#L142-L147).

For [remainder](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/mod/),
use the wider input type in all 16 ordered pairs of numeric types.
The nonzero remainder has the dividend's sign. Check mixed decimals
by type and value. Test zero divisors and [nonfinite binary operands](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/expression_mod.js#L89-L100)
separately. Preserve the exact stored inputs through cursor readback.

The [cases](mongo80/numeric_cases.py) cover exact binary quotients,
perfect squares, small powers, logarithms of exact powers, the
exponential at zero, null operands and selected invalid domains.
They include a C cursor and nested map and reduce expressions.
General real powers, unbounded decimal quotients, cancellation after
intermediate overflow and precision-sensitive transcendental values remain open.

#### Nonfinite and conditional remainders

The [remainder cases](mongo80/remainder_cases.py) apply the wider
type rule to [published binary special cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/expression_mod.js#L94-L100).
This extrapolation to Decimal128 is an inference. Of 57 ordered
operand pairs each includes a decimal and a nonfinite operand.
For an infinite divisor and finite dividend preserve the dividend's
numeric value at decimal width. Include an integer one above
`2^53`. For a NaN divisor or nonfinite dividend expect decimal NaN.
Compare the numerical class, leaving quantum and NaN payload open.

For four dividend types and six forms of zero, leave the field
remainder in the unused branch of both conditional syntaxes, a
later switch condition and the last coalescing expression. Require
the exact original field in each result. Separately project a
missing or null dividend with the same zero and require null.
For a selected zero divisor use the [published coalescing case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/ifnull.js#L77-L79)
and apply its error group to the other two operators with the
same fields. Bind each C error to that call's reply. Read back
the full collection on both paths. The selected operands are
binary doubles. The decimal zero checks retain their own verdicts.

### Trigonometric and hyperbolic expressions

The [model](mongo80/angles.py) expects BSON doubles for nondecimal
inputs. At the origin check exact function values, using one for
the inverse cosine and inverse hyperbolic cosine inputs. Check signed
infinities at the endpoints of [`$atanh`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/atanh/),
invalid domains, specified infinite inputs, missing values and null.
For [`$atan2`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/atan2/)
the vertical component comes first and null takes precedence over
NaN. Check NaN by its BSON double type and IEEE classification.
No NaN payload or sign is prescribed.

For other finite angles the [histories](mongo80/angle_cases.py)
request explicit `$round` in the pipeline. Compute the mathematical
function using the standard library on bounded inputs. Exclude
singularities and any result within 0.001 of a half tie after
decimal scaling. Check the resulting rounded double exactly.
Unrounded accuracy on general inputs, signed zero, Decimal128,
overflow and branch cuts remain open.

#### Width and the leading digit

The [rounding projections](mongo80/round_boundaries.py) ask
for the BSON type of the result separately from the value.
For the four largest and five smallest int32 inputs round at
places −1 through −10. Also return the numerical answer on an
int64 copy and the int32 truncation. The [release example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/round_trunc.js#L78-L80)
widens positive overflow. Predict widening for both signs and
test the [manual's type rule](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/round/#returned-data-type)
independently. A type match cannot validate the numerical int32
result measured in the arithmetic projections.

For the [actual returned number](mongo80/round_types.py), determine
int32 overflow by exact integer quotient and remainder on the input.
On each overflow compare two predictions against the same reply.
The numerical prediction requires the widened signed result. The
type prediction checks for a BSON int32, without inferring any
particular replacement value. Both require exact truncation and all
unaffected fields. A same-width value with the wrong sign fails the
numerical prediction. A correct widened result fails the type check.
Apply both checks on the wire, on the raw C database command and
when the C aggregate helper drains its cursor.

At place `−k` for a positive or negative integer with `k` digits,
the manual's zero rule and its nearest rule diverge above half
of `10^k`. Test the two adjacent integers, the exact tie and the
largest value with that many digits. Cover one to nine digits in
int32, fifteen in double and eighteen in int64 and decimal128.
Use only exactly representable inputs. Return the truncation at
the same place and round one place farther left as controls.
Compare the two predictions on the same ordered rows. A full
readback verifies the original inputs on the raw and C paths.

#### Arithmetic projections by engine

The [projection controls](mongo80/arithmetic_plans.py) store each operand
and select one document by its key. Test rounding on both sides of
the int32 limits and near ties at the tens place. Check seven negative
places, overflow to int64 and a long carrying the lower int32 limit.
Check ceiling and floor separately on signed decimal and double
infinities, finite values and NaN. The [decimal tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/platform/decimal128_test.cpp#L1345-L1363)
preserve special values under each rounding mode. Applying that
result to both projection operators is an inference. For remainder
use the product of four dividend types and six signed or scaled
zero representations. Verify a nonzero divisor for each type.

Use a private deployment per family and setting. Read back the
setting and require [query planner evidence](https://www.mongodb.com/docs/v8.0/reference/explain-results/)
for each exact projection. A classic winning plan has a stage
and no slot-based plan. For the slot-based control require a query
plan stage and a nonempty slot plan description. Require the complete
pipeline to have been optimized into the query. A fallback does
not establish a slot-based control. The plan check describes the
explanation and cannot prove the next call took the same path.
Run the separate C command checks on the default settings. For each
zero divisor compare the server reply and driver error using a new
binding. Verify ordered collection contents after each family.

The [key lookup tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/idhack.js#L76-L97)
distinguish a non-simple projection on a single `_id` from an
express lookup. Check separately for an `IDHACK` node at the
root or immediately under a projection on the permissive setting.
Keep the slot plan requirement for that control. Two further
shapes use an unindexed equality on a second copy of the key.
The first applies the same projection. The second adds a
[group stage](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/group_pushdown.js#L474-L478)
on the original key. Each group has exactly one row, so its
first member preserves every projected field. Require a separate
`$group` stage for the classic case. For the slot-based control
require `GROUP` in the winning query plan and the slot plan.
The C controls retain the default keyed lookup.

Check the rejection of each literal and field zero separately from
the error number. The [command examples](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/expression_mod.js#L89-L92)
name a code for three input types. The [scalar](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/expressions/sbe_mod_expression_test.cpp#L220-L242)
and [block](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/expressions/sbe_block_expr_test.cpp#L4138-L4178)
tests include decimal zero. Keep the two specific codes on every
original case. Independently require a failed command with a
positive code and nonempty message, without a cursor, item error
or write concern error. The C helper must fail and return the same
server code reported in that reply. The separate check uses a fresh
binding for each call. A failure of the original code requirement
still fails the step.

For ceiling and floor, score the [release type
assertions](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/exec/sbe/sbe_math_builtins_test.cpp#L144-L215)
separately from the exact numbers. Extend the finite examples to
the same projections of both signs of infinity and NaN. The tag
comes from the operand. A decimal and a double are distinct even
when they represent the same number. A wrong value in the expected
type still fails the numerical check. Apply this distinction to
the raw and C database commands and to the decimal infinity
collection cursor cases.

### Numeric reductions

The [reduction rules](mongo80/reductions.py) use a single array's
elements or two or more separately evaluated operands. Keep arrays in
the latter form intact. Sum, mean and deviation ignore nonnumbers.
Extrema discard null and missing values, then select in
[BSON order](https://www.mongodb.com/docs/v8.0/reference/bson-type-comparison-order/).
Compare arrays of integers lexicographically. Require an unambiguous
representation at each selected extremum. With no contributing values
the sum is zero and the other results are null.

For a numeric group or window key use the [numeric comparison](#numeric-comparisons)
equivalence class, including equal numbers at different widths, signed
zero and NaNs. Preserve separate classes for false and null. The
[grouping tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/group/numeric_grouping.js#L1-L22)
constrain membership without selecting the width of every output key.
For these [histories](mongo80/numeric_fold_cases.py) accept only a key
representation in that class's input rows. Require the complete ordered
member list, count and sum. For each window partition require the source
rows, the same count and sum and the running total in identifier order.

For the sum and mean in an expression, group or bounded window, filter
the operands first. Use only the current frame when selecting the
widest type. An integral mean has type double. Exclude integral means
where converting the sum to double first changes the rounded quotient.
For binary floating-point inputs bound every aligned partial sum to
53 bits, with a separate test for overflow to signed infinity.
For decimal inputs, require exact decimal components and bound every
partial sum to 34 digits at their common scale. Permit a separate
like-sign overflow at the maximum decimal exponent. Divide by the count
of contributing operands in a fresh Decimal128 context with ties to even.
The [release accumulator assertions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/accumulator_test.cpp#L86-L129)
check numeric value and type. Check both in decimal sums and means,
independent of trailing zeros. Require the original Decimal128 bits on
readback, including through the C driver.

For each of the three roles, compute standard deviation from numeric
values in one expression, group or window. For `n` observations set
`y = 2x` and `S = n * sum(y²) - sum(y)²`. The population variance is
`S / (4n²)` and the sample variance is `S / (4n(n-1))`. A single
observation has zero population deviation and null sample deviation.
For the removable singleton the [slot-based accumulator tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/exec/sbe/expressions/sbe_removable_stddev_test.cpp#L135-L161)
give the zero an int32 tag. Require the typed result in the bounded
frame and the monitored C cursor, including on the second batch.
Score the manual's double prediction on every row separately. The
[classic test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/window_function/window_function_std_dev_test.cpp#L72-L86)
reads a double. Require the double in a separate controlled classic
case. Keep double precision for the ordinary numeric roots when the
rational identity holds exactly.

For a removable integral sum, independently test the manual's widest
input rule and the [typed window vectors](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/exec/sbe/expressions/sbe_removable_sum_test.cpp#L115-L160).
The latter require int32 for small integral results even with a long
operand. At the [signed lower boundary](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/exec/sbe/expressions/sbe_removable_sum_test.cpp#L235-L270),
the specific frame containing the minimum long and int32 minus one
has an expected long equal to the signed minimum. The manual predicts
a double. Keep the same two predictions when the frame follows an
expired double or decimal. These extensions test whether the current
frame suffices to predict the type. A subsequent filter also checks
the four rows after the boundary independently.

The [controls](mongo80/window_cases.py) set and read back the
[engine setting](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/query_knobs.idl#L45-L58)
in a fresh process. Explain the same pipeline with execution statistics.
Require the internal window stage for the forced classic plan, and an
executed `window` node for the slot-based control. Check the row counts.
A configuration value alone gives no evidence of plan selection.
Decimal standard deviations, rounded intermediate decimal subtotals,
inexact roots, general nonfinite inputs and general array ordering remain open.

### Medians and percentiles

Require the method name `approximate` for all three roles. A
[`$median`](https://www.mongodb.com/docs/v8.0/reference/expression/median/)
returns one value. A
[`$percentile`](https://www.mongodb.com/docs/v8.0/reference/expression/percentile/)
returns an array with one entry per probability in caller order,
including repetitions. The
[score inventory](inventory/scores.jsonl) checks the two worked
examples for the same five students. In groups, the
[approximate algorithm](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/percentile/)
allows variation. For constant distributions every probability selects
the common value. Also require the true minimum and maximum at endpoints
zero and one, including on nonconstant groups. This follows the
[accumulator example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/accumulators/percentiles_approx.js#L42-L56)
and [digest tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/percentile_algo_tdigest_test.cpp#L198-L220).
Exercise positive, negative and zero maxima with repeated endpoints
in request order. Compare numeric values without requiring a particular
BSON numeric width. The
[cases](mongo80/quantile_cases.py) include nested operand expressions,
partitions and rolling windows.

The probability argument must resolve to a nonempty constant array.
Accept command variables, variable elements and constant array
concatenation. Reject a row reference even when every row has the
same value. Reject missing, nonnumeric, nonfinite or out-of-range
probabilities and reject `p` on a median. Check the
[release diagnostics for window arguments](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/setWindowFields/percentile.js#L138-L160)
separately from rejection in the other two positions.

In an expression, take the top-level numeric elements of an array,
or a numeric scalar as a single observation. In a group or window
evaluate one input per row and ignore array values. Skip binary and
decimal NaN. Include either infinity at the ordered endpoints.
The finite input domain uses numbers with magnitude at most 2^50
that can be represented exactly as doubles. Exclude general decimal
rounding. With no eligible observations, require a null median
and an array with one null per requested probability. A group absent
from the input contributes no row at all.

For a nonempty sorted sample of size `n` use zero-based index
`max(0, ceil(n * p) - 1)` in the discrete profile. This selects
the lower middle observation for an even count. See the
[discrete algorithm tests](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/percentile_algo_discrete_test.cpp#L74-L138)
and the [sharded example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/query/agg_percentile.js#L35-L64).
Check each window frame in its own partition. Apply this profile
to expressions, selected windows and the
[small groups](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/accumulators/percentiles_approx.js#L112-L123)
in the cases. The model caps nonconstant groups at 32 numeric values
for interior probabilities, with a separate 400-value limit for the
release's 90th percentile example. These are model limits. The
release gives no uniform error bound on arbitrary compressed groups.

The [release profile for a window without numbers](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/setWindowFields/percentile.js#L26-L62)
requires an array of nulls. Score the
[general empty-window rule](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/setWindowFields/)
requiring scalar null independently, on an empty frame and a frame
containing only strings. The [rank cases](mongo80/quantile_ranks.py)
also require the monitored driver to return the complete ordered
rows across batches of two.

### Percentiles across owners

The [routed cases](mongo80/shard_quantiles.py) use the
[8.0.38 merge schedule](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/query/agg_percentile.js#L16-L109).
Split the empty ranged collection at -100, 0 and 100. Move both
nonnegative ranges before writing. Insert the identifiers from -200
through 199. Check the catalog, the 200 rows on each member and
the routed results against the same placement model. Count every
document, but include only numeric inputs in the ordered sample.

| Values on the first owner | Values on the second owner | Global 90th percentile |
|---|---|---|
| 1 through 200 | 201 through 270 and 1 through 130 | 230 |
| -200 through -1 | Strings | -21 |
| Strings | 200 down to 1 | 180 |
| Strings | Strings | Null entry |

The overlap case has 130 duplicated values. The global rank selects
the 360th observation. The local 90th percentiles are 180 and 250.
For a second pipeline, group identifiers by their nonnegative
residue modulo 25. Each owner has eight documents in every group.
Check the count, lower median and four percentile positions with
a repeated request. Sort by residue and require batches of 7, 7,
7 and 4 rows. Repeat with libmongoc and check all continuations.
Separately reject a row-dependent probability on the router. After
the error require the same collection identity, four ranges and
full member contents.

### Operator rejection checks

Each [case](mongo80/operator_trials.py) identifies a role, an operator
and a constraint. Start with a known collection. Check a valid request
using that operator and then change the relevant argument or context.
For a command failure require `ok:0`, the specified code, a nonempty
message and no successful cursor or item errors. Read the complete
population again in identifier order. A rejected read cannot alter it.

The [C command](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/doc/mongoc_database_command_simple.rst)
uses another collection with the same population. Require exactly one
command-started event per call. On command failure check a false
return, the failed BSON reply, a nonempty error and the version-two
server domain. Require the driver code to equal the reply code even
where more than one release code is admissible. The audit counts a
pair only after all observations pass on both paths. A surrounding
stage in the same invalid request gets no credit as the tested operator.

[Window cases](mongo80/window_constraints.py) cover all 32 functions.
The [release parser cases](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/setWindowFields/comprehensive_parse.js)
distinguish an unordered document frame, a missing or compound range
order, and a descending range order. With a rank operator, an explicit
frame takes precedence over a missing order. Derivative, integral,
smoothing, shift, interpolation, carry-forward and quantiles have
separate frame or ordering constraints. The [selection tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/setWindowFields/n_accumulators.js)
distinguish inner and outer ordering and give different admissible
codes for missing, fractional, nonconstant and nonpositive counts.

The [group cases](mongo80/group_constraints.py) cover the 23
accumulators separately from their expression and window uses.
The [group grammar tests](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_group_test.cpp#L1071-L1089)
distinguish a bare list of arguments from a single expression that
returns an array. For example, a literal-array push succeeds and the
same bare array fails. Require `$count` to take an empty document.
Check each ordered selection for missing and extra arguments, invalid
inner sorts and count constraints. The [release error list](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/libs/sbe_assert_error_override.js#L160-L162)
admits a shared alternate for three count failures. Those alternatives
do not apply to missing fields. Check initialization and accumulation
array errors separately and retain invalid quantile method and
probability checks. When the sources prescribe only rejection, require
a positive integer code and compare it within that C call. Do not
infer a literal code from the validation run.

The [expression cases](mongo80/expression_constraints.py) use one
document with strings, dates, arrays, fields containing documents and
numeric values. Check the [single operator rule](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression_test.cpp#L1649-L1666)
separately for variadic operators and literal values. The audit lists
these cases in `documentGrammarOnly` when no operand rejection applies.
For fixed argument lists check both neighbors of the required count.
For array truth tests distinguish an empty argument list, a list with
two array expressions and one scalar field. A scalar field is one
argument with the wrong value type. Test both positions independently
for [set operations](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/set.js#L131-L149).
Keep invalid field lookup, branching and binding documents separate
from date conversions, numeric domains and object conversions.

For [`$toHashedIndexKey`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/toHashedIndexKey/)
use the input expression directly. The general argument-list convention
does not distinguish an array operand here. Apply the [array operand rule](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/expression_test.cpp#L1754-L1762)
and check both published [array vectors](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/hasher_test.cpp#L291-L299).
For the unlisted pair of equal identifiers, require the same BSON int64
from a literal array and the array of field references. This is a
relational test. No target-derived key is part of the specification.

In [calculated cases](mongo80/expression_domains.py) evaluate the two
pipelines before dispatch. Reject a test definition unless the first
pipeline succeeds and every alternative for the second pipeline fails
with the intended rule present. Preserve that rule's numeric codes.
Among other cases check divisors, inverse function domains, both
operand positions, selection counts, nested array inputs, string byte
limits, conflicting regular expression flags and date boundaries.
Read the entire original document back, including its BSON timestamp.
For [metadata](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/),
use a scan on a non-indexed field. The unavailable index key must be
absent. Asking for a text score without a text search fails.

The [date parser](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/dateFromString/)
prohibits a timezone argument when the input ends in `Z`. Check the
redundant name `UTC`, zero offset `+00:00`, nonzero offset `-05` and
`Europe/Amsterdam` separately. The [regional example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/expressions/date_from_string.js#L706-L711)
specifies a conversion failure. Retain any successful response to a
prohibited form as a discrepancy. A fully decoded mismatch at the
rejection position of an unchanged case permits only the
independent final read. Neither that read nor a passing alternative
can give a failed pair credit. The audit lists planned operators with
zero passing pairs in `withoutPass` and operators with no planned pair
in `withoutPair`.

Of 154 expression entries, 153 have valid controls and invalid cases.
The [remaining entry](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/vectorSearch/)
describes a pipeline stage under an expression directive. Keep the
stage success and the standalone expression rejection separate. The
former cannot supply a successful expression control.

The [update cases](mongo80/update_constraints.py) cover all 22 roles.
Apply one valid modifier to a populated collection, then send a
separate one-statement update that must fail. For an [item error](https://www.mongodb.com/docs/v8.0/reference/command/update/)
require `ok:1`, zero matched and modified counts, one
`writeErrors` member with index zero, a nonempty message and the
specified code. No upsert, write concern error or top-level failure
is permitted. Check the control's post-update state again. For an
insert-only control this includes the document that was just upserted.
The [raw C command](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-rpc.c#L173-L186)
must return true with that same BSON envelope and no call error.

Distinguish invalid arithmetic operands from nonnumeric targets.
Check path conflicts, an immutable identifier, record and array types,
missing positional matches and modifier arguments. Preserve the type
of `true` in a pop request even though its positive control uses
integer one. For [push](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/update/push_node_test.cpp#L63-L79)
and [addToSet](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/update/addtoset_node_test.cpp#L64-L84)
an invalid integer in `$each` gives different error codes. Check each
one in the proper modifier context.

The [find cases](mongo80/query_constraints.py) cover all 39 query
operators and three projection operators. For a text predicate or
proximity query first build the required index in a fresh database.
The audit requires this additional success on each path. The remaining
checks use the insert, control, rejection and final read. Check selectors
and projections separately even where both use the same keyword.

The audit identifies cases moving a field operator to the selector
root in `rootPlacement`. These establish a placement rule. For example,
an equality operand that matches a field still fails at the root.
For [negation](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/matcher/expression_parser_test.cpp#L416-L444)
also check empty and bare string operands. Distinguish malformed
candidate lists, type tests, bit masks, geometry, distance bounds,
logical clauses and regular expression flags. In [find projections](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/query/projection_ast_test.cpp#L709-L731)
distinguish two positional paths from a repeated positional token,
and a slice argument count error from a nested element predicate error.

The [pipeline cases](mongo80/stage_constraints.py) distinguish stage
arguments from expressions inside them. Check field specifications,
replacement roots, unwinding, filtering, sorting, counting, sampling,
window and gap stages, grouping and both kinds of buckets. Preserve
the distinct [bucket boundary](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_bucket_test.cpp#L280-L355)
and [automatic count](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L567-L646)
codes. Check a dollar-prefixed field name, an embedded null byte and
a dotted name as separate count specifications. For limit and skip
use ordered rows so the counts have a deterministic effect.

For [skip](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/skip/)
and [limit](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/limit/)
keep the signed 64-bit bound distinct from each lower bound. A limit of
zero must fail. The [8.0.38 command test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/match/skip_with_limit.js#L130-L146)
requires a zero skip to preserve every row and distinguishes negative
or oversized counts by stage. The [overflow test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/bugs/skip_limit_overflow.js#L92-L106)
combines a zero skip with the maximum limit.

The manual says that skip must be positive. Score this rejection
independently on the zero control with both BSON integer widths.
The C comparison uses a temporary binding to require equality of
the server error code and the reply code. It reads no prior handle
and cannot supply any value to another call. Under the release rule,
require the complete ordered batch. Then submit a negative skip and
check its command error. A passing release pair gives no credit to a
failed manual comparison.

Use a database aggregate for `$documents`, a self-reference for the
recursive lookup and inline documents for ordinary lookup and union.
Build a planar index before checking proximity options. For the
output stages give each path its own database. The successful control
writes a copy marker of one. A nonterminal output stage with a marker
of two must fail without changing the destination. Read the destination
and verify the original marker and every copied field.

The [diagnostic cases](mongo80/diagnostic_constraints.py) use the same
deployment type on both paths. On a [direct replica connection](https://specifications.readthedocs.io/en/latest/server-selection/server-selection/#topology-type-single)
the [raw command mode](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-database.c#L190-L207)
does not set the write bit, even for an insert. For a default primary
preference require the [OP_MSG command builder](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-cmd.c#L765-L799)
to add `$readPreference` with mode `primaryPreferred`. Keep the field
out of the caller's arguments. The standalone and default router
events omit the field.

On a standalone inspect one collection
or its primary index, excluding shard metadata and requiring BSON dates.
Match an active [current operation](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/currentOp/)
by the unique comment of the command under test. For query statistics
isolate the command and namespace. No find has occurred there yet.
This check assumes the release stage is available on the test host.

Use a replica set for the catalog, settings, sampled queries and two
session listings. The local listing reads memory, the stored listing
reads `config.system.sessions`. Filter both by a UUID reserved exclusively
for listing filters and
check the [shared request grammar](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_list_sessions.idl#L39-L64)
on each path. On the router require an empty distribution for the
fresh unsharded namespace. Empty controls apply to those selectors
only. Other sessions, settings or operations may exist.

The [change stream cases](mongo80/stream_constraints.py) open a
collection watch with a zero initial batch on a replica set. Bind the
live 64-bit handle, opaque post-batch token and operation timestamp
separately. On the C path encode one call at a time after its required
handles have been checked. Close that handle before the rejection and require it in
the killed list alone. A missing or failed close prevents credit.
For a non-document argument the [command tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/change_streams/change_stream.js#L20-L30)
allow 6188500 or 50808. The [parser test](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_change_stream_test.cpp#L463-L484)
names only the latter. Neither alternative applies to an unknown field.
Use the same token for both resume options when checking their
[mutual exclusion](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_change_stream_test.cpp#L519-L599).
Check each one against the bound operation time as well. For the
[split stage](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/change_streams/split_large_event.js#L9-L48)
distinguish use outside a stream from repetition and nonfinal placement.

For the [rank fusion cases](mongo80/rank_constraints.py) first read
the two feature flags and the feature compatibility version. Run on
the dedicated enabled member. The weighted control combines two orders
without a score tie. Check the resulting documents and their order.
A feature rejection cannot satisfy a grammar check. Distinguish the
[weight map errors](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/document_source_rank_fusion_test.cpp#L1064-L1209)
for an unknown key, an excess key, a string value and a negative
weight. Check input names, empty selections, unranked branches and
document rewrites separately. The [placement restriction](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/rankFusion/rank_fusion_not_allowed_in_sub_pipeline.js#L9-L39)
applies inside either lookup or union, including both orders of nesting.

The [search controls](mongo80/search_constraints.py) check MongoDB's
integration with a local scripted peer. After inserting three records,
read the catalog identity on that same connection and require its UUID
in the forwarded request. Keep peer responses fixed in the contract.
Advance the C program one call at a time. Require both text batches
and the remote continuation, only the metadata result for a metadata
query, one local document under a vector limit of one, and the selected
index definition for a named listing.

The catalog lookup, invalid request and final read require peer silence.
Reject [prohibited facets](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/facet/),
late or mixed leading stages, conflicting selectors and the release
[vector restrictions](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/with_mongot/vector_search_mocked/vector_search_error_cases.js#L39-L60).
These checks do not establish managed service availability, index
construction, relevance or vector ranking. Record the expression entry
for `$vectorSearch` separately. A stage success cannot establish an
expression form.

### Window functions

[`$setWindowFields`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/setWindowFields/)
uses a separate logical order per partition. Append each output to
the original row after evaluating all functions against one snapshot.
For document frames, select by inclusive relative position. For range
frames use the current key plus the specified offsets, scaled to the
declared unit for dates. An unbounded endpoint reaches the partition
edge. A missing frame spans the whole partition for aggregate functions.
Empty sum and count return zero, push and addToSet return empty arrays,
and the covered scalar aggregates return null. Check the final stream
without imposing order unless a later sort supplies one.

The [model](mongo80/windows.py) computes rank with gaps and dense rank
without gaps. Tied ranks do not imply a known position among peers.
Require total order for relative shifts, document numbers and ordered
folds. Shifts beyond a partition return the constant default or null.
The [cases](mongo80/window_cases.py) include invalid order, implicit
frame, unit and bound combinations and a batched C cursor. More
window functions, calendar units, compound partitions, collation,
resource limits and snapshot isolation remain open.

### Paired observations and ordered series

The [series model](mongo80/series.py) uses exact ratios on small
integer inputs. For `n` complete numeric pairs, compute
`n * sum(xy) - sum(x) * sum(y)`. Divide by `n²` for the population
and by `n(n-1)` for a sample. An empty window or insufficient
sample yields null. The [population page](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/covariancePop/)
includes a shared note saying null for one observation and shows zero
in its example. The [sample page](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/covarianceSamp/)
also attributes zero to the population operator. The
[one-row release case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/setWindowFields/covariance.js#L16-L27)
requires population zero and sample null. Retain the shared note's
population null prediction separately.

For the derivative require an explicit frame. Divide the change in
height by the change in coordinate between its endpoints. With time
coordinates, use IEEE 754 double division by elapsed milliseconds,
then multiply by the requested unit in milliseconds. Re-extraction
checks all three [published hourly rates](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/derivative/).
The third distinguishes this order from first converting the
interval to hours. Preserve the exact final double. For the
integral, sum interval widths times the mean of the two endpoint
heights, with the whole partition as the default frame. An output
time unit requires date coordinates. For exponential smoothing seed
with a numeric first value, ignore nonnumbers and compute
`a * current + (1 - a) * previous` with a supplied alpha or
`a = 2 / (N + 1)`. Require exactly one parameter.

On an evenly spaced axis interpolate between known surrounding
values. Leave leading and trailing nulls in place. Carry-forward
uses only preceding values and resets at each partition. Both can
populate new fields from the same unmodified input. The
[histories](mongo80/series_cases.py) use a single ascending key,
complete derivative endpoints and short sequences. Decimal inputs,
nonfinite observations, irregular interpolation, tie handling and
other inexact calculations remain open.

### Filling fields and generating coordinates

The [gap model](mongo80/gaps.py) partitions on present string or
integer fields. [`$fill`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/fill/)
keeps the same documents. Compute replacements from the original row
or the observations in its partition. Only missing and null targets
can change. Interpolation requires one unique sort key per partition.
Permit the same coordinate across partitions for 8.0.20 onward.
For carry-forward, the [release expansion](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/fill/fill_parse.js#L60-L65)
uses no sort if none is supplied. Check every input ID exactly once
and carry only the last non-null value according to stream order.
Also check explicit upstream sorts in both directions. The
[field declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_fill.idl#L34-L54)
makes both instructions optional. The specification interprets an
empty instruction as leaving the field untouched, even alongside an
active assignment. Independently score the manual's error predictions
for a missing carry sort and an empty instruction.

[`$densify`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/densify/)
retains every input, including duplicates and documents with no
coordinate. Add one document for each absent grid position containing
only the partition keys and coordinate. With explicit bounds use
`lower + k * step` for nonnegative `k` while below the upper bound.
Equal bounds add nothing in 8.0. With full or partition bounds, span
the respective observed minimum through maximum. The
[full-range tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/densify/partitions.js#L256-L317)
require one copy of each occupied point on a grid without input
duplicates. An off-grid original does not shift the grid.
Check unordered output unless a following sort
establishes a total order. The [cases](mongo80/gap_cases.py) select
positive integer steps on int32 or fixed-duration UTC date axes and at
most 128 candidate coordinates per partition.

The [numeric grids](mongo80/numeric_grid.py) add one unpartitioned
full range with distinct finite doubles and Decimal128 coordinates.
Require a positive finite double or Decimal128 step and at most 1,024
result rows. Interior originals lie on the generated grid. Start at
the smallest input, add the step repeatedly and stop at the greatest
input. A candidate that reaches an original takes its BSON type before
the next addition. A candidate that passes the last input adds nothing.
Reject nonadvancing computations from this profile. Check generated
Decimal128 values by number and type, leaving their exponent free.
Preserve the encoding and identity of every original.

The [release cases](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/densify/decimal.js#L33-L112)
distinguish adding double tenths after a double half from adding
Decimal128 tenths. The double sequence includes a position just below
1. A decimal step produces a decimal value after the half and reaches
1 exactly. The [precision and error examples](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/densify/decimal.js#L114-L157)
also check a step with 22 fractional digits, a sorted prefix with a
step of one thousandth, and code 5876900 for explicit decimal bounds
with a double step over doubles. Use `--suite gaps` to check the
raw cursor, monitored C batches, error reply and unchanged data.
Nested paths, calendar increments, arbitrary mixed numeric axes and
server resource limits remain open.

### Selecting values from arrays, groups and windows

The [selection model](mongo80/selections.py) chooses the operator role
before evaluating operands. An array expression acts on one row. A
group accumulator reduces all matching rows. A window function first
restricts the partition to the current frame. In that scope take the
first or last n in order, retaining nulls. For minimum and maximum n,
filter nulls and missing values, then select the smallest or largest
elements, preserving multiplicity. Require positive counts. For
expressions the count may come from another field in the same row.

For top and bottom, order the selected rows by the function's own
`sortBy`, then evaluate `output` for the winning rows. Require a unique
sort tuple, with no assumed tie breaker. Check membership and
multiplicity of ranked and extrema arrays, leaving their presentation
order open. Restrict these cases to integral keys and nonempty frames.
Ambiguous ties, mixed types, computed group counts and empty N
windows remain open.

The array [first](https://www.mongodb.com/docs/v8.0/reference/expression/first/#behavior)
and [last](https://www.mongodb.com/docs/v8.0/reference/expression/last/#behavior)
pages prescribe explicit null on empty input. Score that prediction
separately. The [8.0 examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/first_last.js#L7-L33)
omit both fields for an empty array, as for out-of-range
[arrayElemAt](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/arrayElemAt/#behavior).
Require explicit null when the array operand itself is null or missing.

### Interval partitions

For [`$bucket`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucket/),
the [partition model](mongo80/buckets.py) sends each scalar key `v`
to the unique lower bound `a` with `a ≤ v < b` for successive edges
`a, b`. Mixed numeric boundaries share one comparison domain. Unmatched
values require an explicit default outside the covered intervals.
Count only nonempty groups. An explicit output list replaces count.
Reuse the group folds on each bucket, preserving input order for
ordered push after a total sort.

For [`$bucketAuto`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/)
on `N` documents and `B` requested buckets without a preferred
series, return no groups for empty input. Otherwise sort by the
grouping expression. Fix the width at `max(1, floor(N/B + 1/2))`.
Take that many remaining rows, then extend through any [equal-key
run](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L172-L268).
Stop on exhaustion. The [last requested bucket](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L281-L308)
absorbs any remainder. Use the next key as the exclusive upper
bound until the last output group, whose maximum is inclusive.

Use canonical BSON order, retaining the original typed boundary
values. Treat missing paths as null keys. Require equal keys to
have a common representation. Compare arrays lexicographically
as whole expression values. For an array path check the manual's
reference to [ascending field sort](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sort/#sort-by-an-array-field)
separately. Rank arrays by their least elements for that check.
Choose distinct minima and keep complete arrays in both answers.

Within each bucket restore the input order before [pushing
values](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/accumulators/bucketAuto_push.js#L14-L75),
taking the first or last values, or [merging objects](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/merge_objects.js#L146-L215).
Require a known input order for these operations on multiple
members. In the manual's artwork example, missing years count
toward the width and contribute no value to `$push`. Use an
explicit sort for the ordered variant. Check price endpoints as
exact Decimal128 values.

For the manual's zero through 99 example calculate all four sets of
preferred edges, memberships and counts. Match the output as an
unordered collection of intervals.
The driver histories use both accepted pipeline containers and
continue an explicitly sorted fixed partition across cursor batches.

#### Preferred numbers

With `granularity`, use the [series model](mongo80/granularity.py).
The [manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/#granularity)
names the preferred series and gives their scaling. Interpret them
as nominal [Renard values](https://en.wikipedia.org/wiki/Renard_series#R10,_R20,_R40,_and_R80_series)
and [E values](https://en.wikipedia.org/wiki/E_series_of_preferred_numbers#E192_subsets).
Use integer hundredths over one decade. For E48, E96 and E192
compare exact integer powers to round the roots to three digits,
with the E192 nominal exception at 9.20. Use every second or fourth
member for the coarser E series. The 1-2-5 sequence repeats by decades.

For a second reading derive the preferred members directly from
`10^(i/n)` for each series of size `n`. Round to two significant
digits for R5, E6, E12 and E24, and three for R10 through R80
and E48 through E192. These precisions are an interpretation of
the examples and series designations. Keep both predictions when
the membership, counts or boundaries differ. For example, member
185 of E192 is 9.19 under the formula and 9.20 in the nominal
series. Test every interval on the same wire reply and C cursor.

* Take the strict predecessor of the least positive first key.
  At each provisional maximum take the strict successor, wrapping
  into the next decade when necessary. Absorb every remaining key
  strictly below it. Start the next interval at that shared edge.
  The [release membership cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L750-L832)
  include an interval that absorbs all remaining input.
* Keep zero as the initial minimum. After a group of only zeros
  use the predecessor of the next positive key, or zero on
  exhaustion. Positive infinity remains infinite in the decimal
  series. Verify [one, many and all infinite keys](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L834-L919).
* For the decimal series restrict finite positive grouping keys to
  binary64 or integer values from 10⁻⁵ to 10⁸. Accept the nominal
  result rounded once or the [scaled binary product](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/granularity_rounder_preferred_numbers_test.cpp#L105-L120).
  Use the release's single [R80 near-zero example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/bucketauto/granularity_near_zero.js#L6-L19)
  separately. It also exercises an int64 count in the int32 range.
* For powers of two calculate adjacent binary exponents from the
  exact ratio. Check the [BSON width transitions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/granularity_rounder_powers_of_two_test.cpp#L62-L135)
  at 2³¹ and 2⁶³. Overflow to [positive infinity](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/bucketauto/bucket_auto_pow2_inf.js#L8-L25)
  in the grouping expression fails with 11785400.
* Check [40258, 40259 and 40260](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_bucket_auto_test.cpp#L922-L958)
  for text, NaN and negative keys respectively. Pair each failure
  with a valid neighboring aggregate and a read of the original input.

The [release tests for decimal series](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/granularity_rounder_preferred_numbers_test.cpp#L60-L75)
also compare doubles with an absolute tolerance of 0.0001.
Use separate [member histories](mongo80/bucket_cases.py) for the
twelve decimal series. Request four and seven buckets after sorting
by descending identifier. Require each count, every identifier in
input order and the same BSON value and type on both sides of every
shared boundary. The bucket documents themselves may arrive in any
order. Require exact integer endpoints. For a finite double with
ratio `p/q` and nominal cut `c/1000`, require
`10 * abs(1000 * p - c * q) < q`. All input keys in this fixture
are outside the error interval around every cut. Test the strict
nominal and rounded-root interpretations separately. These additional
cases give no credit for either exact comparison.

Check the same twelve series and two bucket counts in separate
controls. In one, append [`$unset`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/unset/)
on the entire `_id` and require only the bag of counts and pushed
identifier arrays, with exact order inside each array. In another,
multiply every input key by 10,000 in decimal before encoding it
as an integer. At that scale the two rounding methods give the
same integral endpoint for every selected cut. Check each endpoint
and the same count and order without tolerance.

In a third control, take each adjacent nominal R80 pair in the
decade from 1,000 through 10,000, including the upper decade
transition. Select just the integer midpoint by identifier.
Require one bucket with count one and exactly those two numerical
endpoints. Score the 80 selections separately. No bucket sizing
or absorption decision can move a member between groups here.

#### R80 additions

The [manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/#renard-series)
specifies an exceptional upper limit of 10.3 for R80. The
[Renard table](https://en.wikipedia.org/wiki/Renard_series#R10,_R20,_R40,_and_R80_series)
displays the additional members in a column separate from R40.
These facts give a second reading of the series name. From the
nominal set of 80 members remove the 40 R40 members. The result
starts at 1.03, ends at 9.75 and repeats at 10.3. For example,
the integer 1,015 has neighbors 1,000 and 1,030 in the full series
and 975 and 1,030 in the additions column.

The [release rounding tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/granularity_rounder_preferred_numbers_test.cpp#L62-L121)
refer to the series selected by name. They do not enumerate its
members. Treat the additions column as an independent prediction.
Score it on each of the 80 original midpoint requests, the two
scaled partitions and the two unscaled precision controls. Retain
the same selection, order, accumulator rules and numerical tolerance.
On the C path require the same monitored command. Preserve the
full-series result on every request and the separate rounded-root
checks. No disagreement authorizes accepting either result at will.

#### Dated R80 tables

The 8.0 manual [links to preferred numbers](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/#granularity)
and gives the R80 limit as 10.3. Follow its Renard reference and
retain two dated interpretations of the additional column. The
[August 2024 revision](https://en.wikipedia.org/w/index.php?title=Renard_series&oldid=1240794561)
gives 5.75 at the 31st position. The
[December 2026 revision](https://en.wikipedia.org/w/index.php?title=Renard_series&oldid=1390497805)
gives 5.80. The other 39 additions and all 40 R40 values agree.
The [May 2016 table](https://en.wikipedia.org/w/index.php?title=Preferred_number&oldid=721221223)
on the page linked directly by the manual agrees with the August
2024 table on all 80 entries. All three editions include 3.35
between 3.15 and 3.55 in R40.
The manual does not choose a revision. The earlier table is a
historical interpretation of an external reference. It does not
establish the current ISO standard or its use in MongoDB.

In the [dated controls](mongo80/renard_cases.py), use the table from
2024 as the primary interpretation on a separate schedule. Score
the later revision independently wherever the result differs.
Retain the full-series and later additions checks above unchanged.
At integer scale 1,000, test all 80 full-series midpoints, all
40 R40 keys and each of the 41 distinct additions at offsets
minus one, zero and one. For each key, require strict lower and
upper neighbors, exactly one member with the selected identifier
and unit count. Read the complete source after each group.

The [table verifier](../../../tests/mongodb/contract/renard_tables.py)
checks the three revision identifiers and all 240 entries. It checks
digests of both ordered columns in integer hundredths.
To repeat this optional check with network access, run

```sh
PYTHONPATH=spec/mongodb/8.0 python3 -B tests/mongodb/contract/renard_tables.py
```

The verifier uses the Python trust store. Where Python has its
own certificate bundle, `SSL_CERT_FILE` can select the system CA
file for this command.

#### R40 neighbor controls

The R40 columns in all three dated tables agree. Use these forty
members at integer scale to isolate the intervals from any
decision about the number of buckets or their membership.
Check the integer directly below each member, the member itself
and the integer immediately above it. For each interval also check
the integer floors of its two third points and its midpoint. The
series repeats across decades. For instance, the strict neighbors
of 1,000 are 950 and 1,060.

For each selected identifier check one member, count one and
both exact endpoints. Independently round the fortieth roots to
three significant digits and compare wherever a boundary differs.
Use the same selection and monitored command for both readings.
After each set of forty commands check the original documents
in ascending identifier order.

#### Integer coefficients and binary scaling

For each of the other eleven nominal decimal series compare a
second numerical interpretation on the unscaled precision cases.
The [manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/bucketAuto/#e-series)
describes decimal scaling. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/granularity_rounder_preferred_numbers_test.cpp#L105-L131)
multiply series members by a binary64 multiplier and compare
the results with a tolerance. The tests leave the scale of the
stored series unspecified.

Take the smallest nonnegative integer `p` for which multiplying
the whole nominal table by `10^p` gives integers. The 1-2-5 series
uses zero places, R5 and E6 through E24 use one, and the others
use two. For the [E series](https://en.wikipedia.org/wiki/E_series_of_preferred_numbers#Description)
this corresponds to two or three significant digits. If `m` is
the resulting integer coefficient and `d` the requested decade,
predict the binary64 product of `m` and the nearest binary64
representation of `10^(d-p)`. For example, 33 times the binary64
value of 0.1 need not equal the nearest representation of 3.3.

This is an exact numerical prediction for the same counts and
member lists. Treat it independently of both the tolerance rule
and the original exact decimal or normalized-product checks.
No source requires a particular storage strategy.

The [two-decade controls](mongo80/scale_controls.py) cover all
456 intervals in each of the decades from 0.1 to 1 and 1 to 10.
Split each series into windows of at most 32 intervals. Place a
record at both third points in each interval. Even for a width
of 0.001 the keys are farther from either cut than the tolerance.
Sort by descending identifier and request one bucket per interval.
The two slightly different values in each group distinguish input
order from value order. Check both identifiers in their input
order, count two and contiguous bounds. Require the nominal
partition before evaluating the separate integer coefficient
prediction on the same returned rows. Read the entire source back
in ascending identifier order.

An automatic partition must end the pipeline or immediately lose
its entire `_id` to `$unset`. This keeps symbolic endpoints out of
expression evaluation. Decimal128 preferred edges, other extreme
exponents, spill and memory limits remain open.

### Array expansion and facets

[`$unwind`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/unwind/)
emits one independent copy per array element. Duplicate occurrences
remain separate. The optional position is a zero-based int64, or
null for a scalar or a preserved missing, null or empty value. Under
preservation an empty array loses its field, a missing field remains
missing and a null field stays null. Support nested document paths
without traversing an intermediate array. A sort after expansion must
have unique tuples before the checker can require a particular order.

[`$facet`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/facet/)
evaluates each named branch against the same input, variable scope and
order guarantee. Collect the branch arrays in a single document,
including on empty input. Check unordered arrays as multisets. Check
downstream use of an ordered array, and reject the selected prohibited
stages without creating an output namespace. Size bounds remain open.

### Lookup, union and inline sources

The [join model](mongo80/joins.py) reads a fixed set of named sources
in one database. For [`$lookup`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/lookup/),
treat a missing equality key as null. Match an array of local keys to
scalar foreign keys. Filter by equality before evaluating the foreign
pipeline. Bind local variables once per input document and retain them
through nested lookups. An unmatched row gets an empty array. Check both
collections again after each history.

[`$unionWith`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/unionWith/)
adds all rows, including duplicates, with no ordering guarantee.
In either subpipeline [8.0 checks the namespace](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/lookup/#namespaces-in-subpipelines)
before execution. Require its omission when the first stage supplies
[`$documents`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/documents/)
and its presence for collection reads. Reject output stages. At the
database level, check `aggregate: 1` and a leading inline source,
including both libmongoc pipeline forms. See also the separate
[snapshot joins across shards](#transactional-joins-across-shards).

### Multikey equality joins

For the [equality key cases](mongo80/multikey_joins.py), collect local
keys by traversing document branches of the path. A terminal array
contributes its direct elements, so one of those keys can itself be
an array. Use a single null key when traversal finds no keys. On the
foreign side consider both a terminal array and its immediate elements.
A missing document branch can also match null, even when a sibling
has a non-null value. A scalar member of an intermediate array does
not supply a document branch.

For each local row, return a foreign document once if any pair of
keys compares equal. Keep distinct identifiers even if their keys
coincide. Compare regular expressions as BSON values. Double and
decimal NaN compare equal. A missing or null local key must not match
a foreign undefined value alone. Local undefined values are outside
this evaluator because the release distinguishes execution engines.

Repeat each join with disk use enabled and disabled, then with an
ascending or descending index on the foreign key. Check exact
multiplicities, require increasing foreign identifiers when the
subpipeline requests them and continue the outer cursor. In the
correlated variant remove the matching local identifier and require
the remaining foreign identifiers in decreasing order. Index presence
does not prove that a particular execution strategy ran.

The [release tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/lookup/lookup_equijoin_semantics_lib.js#L962-L999)
supply a separate null probe for `a.0.x`. Keep the expected sets
explicit. Without a foreign index require identifiers 0 through 4,
10 and 11. With either sorted index require 0 through 4 alone.
In all three cases exclude the scalar array at identifier 5. The
general predicate declines numeric foreign paths with a null probe.

### Recursive lookup

For [`$graphLookup`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/graphLookup/),
evaluate `startWith` once per input. At depth zero the frontier is
the resulting scalar or its array elements. At each depth, take the
unvisited foreign documents whose destination key equals a frontier
key and whose query filter passes. Record each document by its ID.
The union of their outgoing keys supplies the next frontier. A node
that fails the filter contributes no edges. Read a dollar-prefixed
query operand as a literal. The optional depth field is a BSON int64.
Stop on exhaustion or after including the maximum depth. Reject
negative and fractional depth limits.

The [model](mongo80/graph.py) follows the manual's cyclic airport
example. Check the exact multiset of results without relying on
traversal order. The [histories](mongo80/graph_cases.py) use integer
IDs, scalar integer or string destination fields, simple names, fresh
output fields and quiescent collections in one database. Dotted paths,
missing and null target keys, sharded data, spills and collations
remain open.

### Recursive redaction

[`$redact`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/redact/)
holds `$$ROOT` fixed at the top-level input document. Set
`$$CURRENT` to the visited document, so a relative path is local
to that document. `$$KEEP` copies the whole subtree. `$$PRUNE`
omits it. Neither visits the children. `$$DESCEND` preserves
scalars and visits embedded documents, including those in arrays.
Retain array order after exclusions and preserve empty arrays.
An invalid decision on a reached node fails the command.

The [model](mongo80/redaction.py) uses separate control values for
the three variables. [Histories](mongo80/redaction_cases.py) test
relative levels, inherited limits and the size of an unordered tag
intersection. String representations of control values, shadowing,
dotted array paths and collations remain open.

### Random selection

For [`$sample`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sample/)
on at most 1,000 distinct input documents, accept any permutation
of a subset of the prescribed size. Require unmodified documents.
Each input ID can occur only once. The [selection predicate](mongo80/sampling.py)
uses the population after any preceding filter. For consecutive draws,
the cardinality is the minimum of the population size and all requested
sizes. [Published release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/bugs/server533.js#L16-L34)
include zero, requests beyond the population and repeated sampling.
Score the manual minimum of one independently for zero. For
[`$sampleRate`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sampleRate/)
in a match stage, require no members at probability zero and all
members at one. At any interior probability every subset is possible.
Reject negative sizes and rates outside the closed unit interval.
Retain rejection of 1.5 because the public type is integer. The release
cases do not specify an alternative conversion. Distinguish malformed
requests with error codes 28745 through 28749.

The [batch histories](mongo80/sampling_cases.py) use a quiescent
collection. Check draws with 100 and 101 inputs and sample sizes
below, at and above five percent of 120. Include a ten-row draw
from 1,000 inputs. For fixed cardinalities that leave a short last
batch, check the first batch, each continuation and the exhausted
cursor. Two interleaved cursors may draw the same members. One
starts with batch size zero. Each positive page must contain
previously unseen input rows on that cursor, as in the
[release uniqueness test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/bugs/server21632.js#L65-L88).
Retain only positions in the input for this predicate. No selected
document supplies a later request. A failed reply changes no state.
On the C path check the monitored requests and the entire drained
cursor. Recheck all original documents on both paths.

Interior sample rates have variable cardinality and require a single
batch here. A correct draw alone establishes neither distribution
quality nor cursor selection.

Use `--suite sample-plans` for the [separate plan checks](mongo80/sample_plans.py)
on a private unsharded collection with the default cutoff. Let `D`
be the number of stored documents. Predict a random cursor when
`$sample` is first, `D > 100` and `20 × N < D`. Require
`$sampleFromRandomCursor` then and `$sample` otherwise. Inspect the
namespace, winning plan and [document sources](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/libs/analyze_plan.js#L732-L764)
in the actual pipeline. Ignore stage names in command echoes, rejected
plans and user data. The [positive](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/sample_pushdown_transaction.js#L19-L47)
and [negative](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/sample_pushdown_with_set_cluster_param.js#L10-L40)
release examples use 30 and 60 of 1,000 documents respectively. Also
check 50, reverse the two stages, and compare 100 with 101 inputs.
The final filter must accept every possible member of the draw.

Use an independent explanation before the transactional aggregate on
a replica set. Check the selection, abort, then read every original
row. On the standalone use the C database command for the plan and
drain a collection cursor with the same stages. A plan discrepancy
does not supply any value for these later calls. Custom cutoffs
remain open.

The [repeated draws](mongo80/sample_series.py) in `--suite sampling`
check the [release regression](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/bugs/server21632.js#L50-L94)
on the private default WiredTiger collection. Use 1,000 distinct
int32 IDs and the same padding on every row. Request ten documents
100 times. Each call must return ten distinct originals. Accumulate
the unique IDs across calls as private predicate state. At the next
call, check that the earlier draws have reached at least 250 IDs.
This is a probabilistic test. It gives no uniformity guarantee.
The final draw must return all 1,000 rows once. No ID from this
last draw contributes to the 250. Use separate series for raw
commands and C cursors. Never compare their random selections.

#### Sampling across two shards

Run the [routed draws](mongo80/shard_samples.py) with
`--suite shard-samples`. Use the same four half-open ranges as the
routed percentile cases. Check the catalog and both sets of 200
resident rows before the first draw. Sample three rows on each
[direct shard connection](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/sample_direct_connection.js#L1-L20).
Each result must belong to the member being queried.

For a [routed selection](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sample/#behavior-on-a-sharded-cluster)
check membership and cardinality on the union of eligible documents.
A draw of 205 must reach both owners, and a request for 403 returns
all 400 rows exactly once. Also draw seven with and without an
identifier filter targeting one owner. Check seven rows after a
first draw of 19. Require distinct IDs across every continuation.
Check the negative-size error and verify that the ranges and original
documents are unchanged. The C path independently checks the routed
commands, cursors and sorted readback. These checks leave migration
and orphan filtering during the draw open.

In the same selection run five additional draws of 1, 9, 10, 15
and 21 and explain each immediately. Apply the strict threshold
to each local population of 200 before the merge. The 15-row case
distinguishes that reading from a threshold on 400. Check the
two [winning plans](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/optimize_sharded_sample_with_orphaned_docs.js#L41-L66)
by shard name. Require both `QUEUED_DATA` and `MULTI_ITERATOR`
for the optimized case, or `COLLSCAN` for the scan, along with
the corresponding document source. Follow only winning input
stages. A plan difference cannot change the subsequent draws.
Keep the [release example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/optimize_sharded_sample_with_orphaned_docs.js#L136-L147)
distinct from this layout, which has no orphans.

Check each local sample size as an integer. A [split pipeline](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/pipeline/pipeline_test.cpp#L4089-L4124)
can push a bound onto each shard. For this [merge of sampled streams](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/query/agg_mongos_merge.js#L202-L209)
accept a single trailing [integer limit](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/limit/)
equal to the requested size or its omission. Reject an internal,
repeated or conflicting limit. This bounded optimization is specific
to the local plan check.

#### Sampling from a view

Use `--suite sample-views` for [three definitions](mongo80/sample_views.py)
over 400 documents. Omit the pipeline, supply an empty array and supply
a single empty match. In each case check the catalog, explain a draw
of seven, execute it, replace the pipeline with an even-group filter
and repeat. Verify both eligible populations and the full readback on
the backing collection. Use separate databases on the wire and C paths.

The [sampling manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/sample/#random-sort-behavior)
predicts a collection scan on every view. Require `COLLSCAN` under the
winning plan on the [backing namespace](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/views/views_aggregation.js#L168-L177)
and an ordinary `$sample` stage. The [view manual](https://www.mongodb.com/docs/v8.0/core/views/create-view/#aggregation-optimizations)
allows optimization of the combined pipeline. Separately check a random
cursor if the optimizer can discard the entire view prefix. This is a
conditional interpretation. Keep the scan requirement for the selective
filter on both paths. A disagreement on an explanation leaves the later
draws and final read independent.

### Reciprocal rank fusion

Evaluate each named selection on the same original rows. Require an
explicit sort for each local branch. Branches may match, sort, skip and
limit. Number rows in each resulting sequence from 1. For document d sum
`weight / (60 + rank(d))` over branches where d occurs. A missing weight
defaults to 1. Combine by original integer identifier and emit each
document once in descending score order. Preserve every input field.

In the bounded model, scale weights to integers in half units and use
the least common multiple of 61 through 60 + collection size to accumulate
exact integer numerators. Require strict separation before predicting a
total order. Check explicitly rounded scores only when separated from a
rounding boundary. Require requested details to stay in metadata until
materialized. Check document presence and leave the diagnostic format
open per the manual's warning. The included Node example uses
`searchScoreDetails` for search inputs. The local selection profile uses
the named `scoreDetails` field. Search integration, arbitrary weights,
ties and explain expansion remain open.

The [8.0.38 declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/query_feature_flags.idl#L141-L153)
default both rank fusion flags to false. On a fresh default deployment
require QueryFeatureNotAllowed (224), including for score details, an
empty C cursor result, no getMore, and unchanged data. Check both
settings and FCV before the wire operations. On a separate process use
the [release startup settings](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/multiVersion/targetedTestsLastLtsFeatures/rank_fusion_upgrade_downgrade.js#L152-L163)
to enable both flags. Verify ranked outputs including weights, limits,
a partial union, projected scores and materialized details. Check
malformed branches on this process. The positive C cases each require
an aggregate followed by two getMore operations in order.

### Writing aggregation results

The [output model](mongo80/output.py) tracks distinct input and output
namespaces. For a terminal [`$out`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/out/)
evaluate the preceding stages, then construct an empty candidate with
the destination index definitions and validator. Check the whole
candidate before publishing it. A duplicate primary or unique secondary
key, or a failed validation, leaves the destination unchanged. For an
absent destination, listCollections must still find no collection.
A successful empty output produces an existing empty collection.
Read both namespaces after execution. Check a copied unique index by
attempting a conflicting insert, including after reopening the store.
These postconditions exercise failure atomicity. Concurrent visibility,
self-output, time series and sharded destinations remain open.

For [`$merge`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/)
the [decision model](mongo80/merge.py) requires distinct scalar keys in
the incoming rows. Find a destination match by `_id` or a single
alternative field backed by a unique index with simple collation.
The default merges fields on a match and inserts on a miss.
`replace` drops old fields absent from the input and `keepExisting`
preserves the entire matching row. An update pipeline sees the old
row as its input, with the incoming row available through `$$new` or
explicit `let` bindings. Preserve the stored identifier when omitted
on an alternate-key match. Reject a conflicting identifier. Check
`fail` on isolated rows and `discard` with both matches and misses.
On strict validation errors, retain every valid write, leave invalid
ones unapplied and require command failure. Multiple conflicting input
keys, compound matches and general partial failure ordering are open.
For the [unsupported action pair](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/sources/merge/all_modes.js#L288-L299)
`keepExisting` with `discard`, require code 51181 and unchanged source
and destination on both wire and C paths. Keep the original independent
action interpretation as a separate cursor comparison.

On one voting primary the [aggregate read concern](https://www.mongodb.com/docs/v8.0/reference/command/aggregate/#read-concern)
rules admit local, available and majority for these two stages.
Reject linearizable without writing. Check the C client's inherited
collection concern, started command, cursor result and destination state
independently, including on rejection.

An output pipeline returns an empty result cursor. The [C driver](mongo80/output_client.py)
suppresses a zero batch size for such a pipeline and preserves an
explicit positive one. Drain it and check for a cursor error before
reading the destination separately. The [published let example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/aggregate-let.json#L207-L293)
constrains the started command and the output collection's contents.

## Master key validation before transport

The [AWS error programs](mongo80/kms_master.py) run with an explicit C
handle and a new, empty key vault on a private replica set. Use both
the default AWS provider name and a named instance. Bind the two
credential fields to fixed labels and install the refusing callback
before giving the handle its provider options. Destroy the original
callback object before creating the handle. No environment credentials,
provider connections or query analysis service are needed.

The [C master key contract](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/doc/mongoc_client_encryption_datakey_opts_set_masterkey.rst#L26-L38)
requires two strings for AWS. Test the empty document, omit each
required field separately and replace each string with an integer.
The [pinned parser](https://github.com/mongodb/libmongocrypt/blob/1.21.3/src/mongocrypt-kek.c#L95-L112)
also limits the field names. Test an extra Boolean field. Require
an encryption error with no callback invocation on these six inputs.

For the two parseable inputs use the C [retry test's placeholder key](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-client-side-encryption.c#L7950-L7978)
and the fixed endpoint `127.0.0.1:1`. Check the first connection
request and [three retries](https://github.com/mongodb/libmongocrypt/blob/1.21.3/src/mongocrypt-kms-ctx-private.h#L61-L65)
on the OpenSSL profile. Each time check the host, port, user data
and error setter. Require the stream connection error with the
callback's message. In every case require no returned key id, no
command event during creation and an empty majority read from
the independent client after cleanup.

The [published error examples](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/json/client_side_encryption/unified/createDataKey-kms_providers-invalid.json#L42-L117)
retain their original prerequisites. The empty input is identical.
The region control keeps the string `invalid`, changes the key and
adds the loopback endpoint. It checks local handling of that string.
It gives no evidence of what AWS would return for the public input.

#### Azure and Google Cloud key fields

Run the [local field checks](mongo80/kms_master.py) with
`--suite queryable`. The [driver specification](https://github.com/mongodb/specifications/blob/master/source/client-side-encryption/client-side-encryption.md#kmsproviders)
allows each provider to have only an `accessToken`. Supply the fixed
label `fixture-accessToken` and install the refusing callback first.
Do this for each default provider and its `:name1` variant. The
[direct token paths](https://github.com/mongodb/libmongocrypt/blob/1.21.3/src/mongocrypt-ctx-datakey.c#L281-L335)
let the adapter check endpoint selection without any token request.

| Provider | Required fields | Optional fields |
|---|---|---|
| Azure | `keyVaultEndpoint`, `keyName` | `keyVersion` |
| GCP | `projectId`, `location`, `keyRing`, `keyName` | `keyVersion`, `endpoint` |

Check each required omission, each wrong field type and one extra
field against the [master key declarations](https://github.com/mongodb/libmongocrypt/blob/1.21.3/src/mongocrypt-kek.c#L21-L91).
These must fail before any transport request. With a complete input,
repeat with and without `keyVersion`. Supply only `127.0.0.1:1` as
an endpoint string. Always provide the optional GCP endpoint to
avoid selecting the service default. Require all four callback
invocations for the [retryable operations](https://github.com/mongodb/libmongocrypt/blob/1.21.3/src/mongocrypt-kms-ctx.c#L1119-L1163).
Check the absence of an identifier, command events and vault writes
on every path. These cases leave service responses and successful
key creation with cloud providers untested.

## Hashed index keys

The [index-key histories](mongo80/hashed_cases.py) specify two
observables. The published string produces its published BSON int64
key, both inline and with an explicit operation collation. For the four
documented inputs 2.3, 2.2, 2.9 and int64 2, bind the first key as an
int64 and require the same value and tag on the remaining three rows.
The [extracted examples](inventory/hashed_keys.jsonl) supply the
inputs. Other keys remain outside the evaluator.

## Server test controls

The `failpoints` selection separates elapsed time from two command
decisions. For a missing or negative delay, accept the setting,
require `InvalidOptions` on the affected hello and confirm readiness
after disabling the point. With a one-second delay and a 100 ms
insert deadline, require the command error `MaxTimeMSExpired`, verify
one entry, disable, confirm the empty collection and check a later
write. The deadline case has no elapsed lower bound. The separate
ordinary delay and injected-error measurements retain their exact
lower bounds, including on repeats.

The [test-only specification](mongo80/fail_points.py) uses the
[server project's documentation](https://github.com/mongodb/mongo/wiki/The-failCommand-fail-point/e21c7d2c7c7fc3327280176518071f1f175b3d8b)
and the [C runner's administrative call](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L2607-L2643).
The page's first inline comment places an error in the example
before the find. The following explicit assertions require a
successful configuration and a failed find. Use those assertions
and the count example to distinguish the two replies.

In a fresh ordinary process, `listCommands` omits `configureFailPoint`
and attempting to enable one fails with CommandNotFound. In a fresh
test process the command is available in the admin database. Replace
the `failCommand` settings atomically. Start the entry count at zero.
Return the cumulative count on every reconfiguration, including
`mode: "off"`. Ignore the data supplied when disabling. Configuration
itself never consumes the point.

1. Select external command names and, when supplied, the application
   name from the connection's handshake. Include the first handshake
   in selection. Another application or unrelated operation consumes
   neither a skip nor an entry.
2. In finite mode consume one entry per match. Disable immediately
   after the last. Persistent mode lasts until replaced or disabled.
   The C driver's [background population inputs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/minPoolSize-error.json#L33-L55)
   also exercise a skip prefix. Count each fired action once.
3. At entry wake waiters for the cumulative count. The test uses
   `waitForFailPoint` with finite `maxTimeMS`. Verify success at a
   reached threshold and expiry with code 50 at a higher threshold.
   On a blocked command require the control socket's wait to finish
   while the worker still has no reply. Measure the lower bound using
   monotonic elapsed time at the worker socket.
4. After any requested delay, close the selected connection without
   a reply if instructed. Otherwise a command error precludes the
   write. A concern error alone applies to acknowledged writes after
   execution. Check the affected count and read the documents through
   a separate connection. Explicit labels override automatic ones.
   An empty label list permits omission or an empty array.
5. Check disablement, then discard the private process. Keep real
   installation and cleanup distinct from relay-based client tests.
   These histories alone cannot complete individual published
   failpoint assertions in other profiles.

Scope is a deterministic external-client subset. Random activation,
internal command selection and thread names remain outside this model.

### Concurrent collection creation

The two [index build controls](mongo80/fail_points.py) exercise the
[release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/create_new_indexes_with_conflict.js#L17-L81)
in a private process per case. Force a single write conflict during
an implicit build. Require the command to finish with the collection
creation flag true, count one entry and check both completed indexes.

In the other case send the build on a worker socket. On a second
socket wait for the pause immediately before collection creation.
Require a successful explicit create while the build is pending.
Check that the worker has sent no reply bytes both at the wait and
after the create. Disable the pause and bind the positive entry count.
The [wait threshold](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/fail_point_util.js#L61-L85)
only establishes a lower bound. A [separate pause example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/awaitable_hello_metrics.js#L42-L57)
demonstrates that a command can enter the same point more than once.
Collect the build reply and check the disabled count again. It must
be unchanged. The worker cannot claim automatic creation.
In both cases require a transition from one index to two and inspect
the exact pair using ordinary and wrapped listings.

### Published server faults

The [native histories](mongo80/server_faults.py) use the
[unified runner protocol](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L1995-L2019).
On a private standalone or one-member replica set with test commands enabled,
execute the named operation in its declared position. Use the
designated client without URI timeout options, primary read preference
and the admin database for both installation and
[disablement](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L232-L268).
Backpressure cases designate a separate client. Transaction cases
use the application client and omit its explicit session on both
controls. Exclude the controls from application event lists.

Bind the nonnegative integer entry count on installation. The
[guide's threshold calculation](https://github.com/mongodb/mongo/wiki/The-failCommand-fail-point/e21c7d2c7c7fc3327280176518071f1f175b3d8b)
uses the count as an integer without specifying a BSON width.
Apply the same domain as the private wire controls. Require exact
addition even across an int32 to int64 transition. For the
[adaptive retry cases](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-backpressure/client-backpressure.md#L105-L157)
require the designated code and labels at each failed callback,
including the command name and request ID of its start. The server
chooses a nonempty message. A successful initial batch consumes
no `getMore` failures. Check cursor or stream status, transaction
state, attempt bounds and readback wherever required by the source.
At disablement require the starting count plus exactly the scheduled
entries. Stop reusing the deployment after a missing disable reply.

For [GridFS downloads](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_reads/unified/gridfs-download.json)
place the interruption after setup and before the metadata lookup.
Both ID and filename downloads must preserve the requested bytes on
recovery. An exhausted or disabled retry stops before any chunk query.
When the case creates a client with retries disabled, use it for both
control and application calls. The
[runner read cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-retryable-reads.json)
always use `client0` for control, even when `client1` reads.

For [explicit session interruption](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-sessions.json#L256-L466),
seed and inspect from a separate client. Check the dirty bit before
and after the interruption. The two attempts use the same transaction
number. The next insert advances it. Destroying that session discards
its lease. In a transaction a first statement interrupted by a closed
connection receives a transient transaction label and no retry.
Check the abort, dirty session retirement and absence of visible writes.

The [acknowledgment cases](mongo80/server_concern.py) use one fresh
standalone server per history. A write returning `ok: 1` must produce
a [successful command callback](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L56-L82)
that carries the command result and supplied write concern error.
Check that callback separately from the failing C operation. Read
the resulting document, collection, index, output or stored file.
In the [metadata upload case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/read_write_concern/write-concern-errors/gridfs.json#L91-L121)
skip one chunk insert. Require its successful acknowledgment before
the metadata error. The cumulative counter advances only once.

The [standalone CRUD checks](mongo80/server_crud.py) exercise nine
published cases. Install one matching fault after any initial data.
On a rejected write require a failed callback and the exposed
[command error](#raw-write-error-documents). A failed collection
bulk returns server ID zero. A rejected client bulk exposes the
exception without a partial result. For the
[acknowledgment case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/client-bulkWrite-errors.json#L373-L437),
require command success with the concern error, a verbose result for
the insert and its stored document. For the
[estimated counts](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/estimatedDocumentCount.json#L149-L272),
disable retryable reads. Exactly one count attempt must return a
server error or lose the socket, with minus one from the C helper.
Bind the request ID of each command and read the collection after
disabling the point. Keep literal synthetic error text confined
to the separate peer programs.

The [implicit-session retries](mongo80/server_implicit.py) seed a
private primary from a separate client. For the five reads, fail the
first find with the published code and check a successful second
find with the same session ID. Keep default read concern absent
and preserve snapshot or linearizable concern without adding
`afterClusterTime`. Check the cursor's initial batch and returned
documents. The peer separately supplies an explicit operation time.

The duplicate [write concern examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command_monitoring/unified/writeConcernError.json#L52-L153)
share one monitored insert. Require two successful command events,
the first with code 91 in the concern error and a retryable write
label. Keep the same session and transaction number on retry. Only
the original result reaches the caller. Require both the seed and
the one new document in the final read.

For [retryable writes](mongo80/server_writes.py), load each nonempty
[initial data set](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3055-L3072)
in a fresh namespace through a separate client with majority write
concern. Install the fault only after that insert. Correlate each
start with its completion by request ID and command name. A
disconnect produces a failed attempt. A labeled rejection includes
the supplied code and labels. In the
[two-rejection example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_writes/unified/insertOne-noWritesPerformedError.json)
both failures carry `NoWritesPerformed` and `RetryableWriteError`.
An acknowledgment error arrives in a successful callback. Retain
the result counts and labels from that attempt. Require each retry
to reuse the specified statement identity. Check visible effects
independently, including the final state after an exhausted retry.

The [commit checks](mongo80/server_commit.py) exercise the
[primary write control](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3380-L3396)
on a private replica member. An unnumbered insert leaves the point
armed. For a numbered increment, read from a separate socket after
the disconnect and before retrying. Require the old value when
`failBeforeCommitExceptionCode` is set and the new value when
it is absent. In the latter case, the [release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/retryable_writes.js#L325-L361)
waits for commit visibility. While waiting allow only the exact previous
singleton, with a 30 second test budget. Retry with the same session
and transaction number only after the committed effect is visible.
Both paths must return the original preimage and leave exactly one
increment. With `closeConnection` false a successful commit returns
its reply on the original connection.

Apply the [batch rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/tests/README.md#L15-L63)
to the C programs. Count each eligible new commit attempt, excluding
replayed statements, skipped attempts and multi-document operations.
An insert group may commit together. Updates and deletes advance
the schedule per statement. Observe the paired command failure
without attributing a reply to the lost attempt. The retried
command must return the complete logical result, including any
remaining suffix. Require a socket error from the C driver's
[failure callback](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_apm_command_failed_get_error.rst).
On exhausted retries require only the successful prefix in storage.
Read the final documents before checking the disable counter.

Keep the [permanent multi-insert exception](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_writes/unified/insertMany.json#L230-L289)
separate. Require exactly two failed driver attempts and unchanged
documents. Each induced interruption needs at least one internal entry.
The guide allows grouping and specifies no upper bound on entries
during a failed grouped commit.

For the [change stream cases](mongo80/server_watch.py), install a
`getMore` failure before opening the watch. The feature cases use
the writer for control. The [runner example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-change-streams.json#L219-L414)
uses the observing client. Only application events enter the cursor
trace. A series of two lost connections can span several public
iterations. Identify reopens by aggregate starts. Check their count,
resumption from the latest bound token, document order, and the
post-batch positions independently of the control counter. A terminal
error keeps the last token.

For `failGetMoreAfterCursorCheckout` require a missing cursor to
return code 43 and leave the activation budget untouched. Bind a live
cursor from a new collection stream and send a continuation on it.
Require one entry and an error reply labeled `ResumableChangeStreamError`.
On each of the 15 admitted C cases, use the application's first
`getMore` request ID to identify its failed callback. Require the code
from the published control and the label in the reply before crediting
the reopen. The [8.0 driver rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L25-L62)
and the [C resume predicate](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-change-stream.c#L34-L55)
both distinguish labeled server errors from connection losses.

The published operation, control document, source gate, actor and
program name must agree before recording a `serverInstallation`
witness. A distinct pool observer can apply to the same case on
different assertion paths. Each needs its own execution verdict.

### Installed discovery faults

For the four [selection failures](mongo80/selection_outage.py) and
three [failed heartbeats](mongo80/heartbeat_outage.py), run a separate
[installation history](mongo80/server_discovery.py). Use one private
seed of the specified topology. Use one router for a sharded case and
one member for a replica set. Create the application pool and attach
its observers before checkout. The control client uses the same seed
without the application name. Exclude its events from the application.

Install the published always-on [handshake fault](https://github.com/mongodb/mongo/wiki/The-failCommand-fail-point/e21c7d2c7c7fc3327280176518071f1f175b3d8b)
on admin before checkout starts monitoring. Require an exact match
of the [application name](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_selection/logging/standalone.json#L121-L235).
Preserve the source command list, including its spelling. The
[handshake specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/handshake.md#L33-L55)
identifies `isMaster` and `ismaster` as spellings of the same legacy
command. This alias does not extend to arbitrary capitalization or to
`hello`. Each matching handshake closes its connection without a reply.

For selection, wait for an unknown description. Check the failed
operation and the start, wait and failure log messages under one
operation ID. Require no application write event. For a heartbeat,
require the [failed callback and topology logs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/logging-replicaset.json#L463-L610).
Keep the independent connection identifier limitations in the ledger.
Destroy the pool before disabling the point on the control client.
For entry counts `a` at installation and `b` at disable, require
integers with `0 ≤ a < b`. The monitor can run again before teardown.

### Installed recovery controls

The [private recovery programs](mongo80/server_recovery.py) use the
same operation inputs, public calls, callbacks and readback as the
[relay histories](mongo80/monitor_recovery.py). Derive each control
from its application, interruption and attempt schedule. Reconcile
the document, owner and position with the [original C examples](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified).
Use the setup client to prepare the collection and install the fault
on admin. Destroy the application pool, disable the point, inspect
the counter and read the collection on that same setup client.
Keep setup and readback outside the application callback stream.

- For three initial monitor failures and four application command
  failures, install before creating the named pool. Require the
  specified unknown or healthy descriptions, native errors, recovery
  operations and acknowledgments. A failed insert leaves no stored
  document. An application read timeout leaves the description usable.
- For four checks on an established monitor, install after the first
  write. In the [zero timeout case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/connectTimeoutMS.json#L1-L221),
  start the measured 750 ms wait after installation. Require one or
  two entries before teardown, no unknown transition and a second
  successful write. The other checks wait for an unknown description
  before the next write.
- For four polling cases, wait for discovery and the first poll by
  the [separate round-trip monitor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-server-monitor.c#L1282-L1351)
  before enabling the handshake failure. A passive observer forwards
  frames unchanged and releases the installation only after the poll
  response. Exclude the setup client from the socket count. Require
  three named sockets, one interrupted application handshake, both
  overload labels and no dispatched insert.
- For two simultaneous shutdown failures, a cancellation and a
  queue of borrowers, arm after the first insert. Check individual
  application results, retry identities, description counts and all
  final documents. The [cancellation example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/cancel-server-check.json#L87-L101)
  selects the command without an application filter.

Require exactly the scheduled number of entries except for the
bounded zero timeout case. Keep socket identities, relay delays,
overlap and cancellation timing on the separate transport histories.
No pool event follows solely from a server counter.

### Server controls for public pool events

Six [pool examples](mongo80/pool_faults.py) require server-side
installation in addition to the [relay scripts](mongo80/pool_events.py).
The original driver cases define the inputs and the required public
events. PyMongo only reports observations. Preserve the C runner
exclusions. Use a separate setup client and process for every case.

For background population, install the exact skip count before
creating the pool. Require a positive increase in entries when the
point is disabled. Observe the published changes, connection closes
or pool states. In [the shutdown example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/minPoolSize-error.json#L32-L159),
observe the failed ping, disable the point on the original setup
client, then observe a successful ping and the second ready event.
Map both control operations separately. The relay history retains
the independent check of the number of skipped greetings.

For [in-use connections](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/interruptInUse-pool-clear.json),
wait for the application's started callback before arming the
monitor delay. Require one to four entries and a monitor timeout,
a pool clear that interrupts the active operation and the specified
connection, command and retry events. Disable the point and read
the stored documents independently. The three cases exercise a
non-retried read, a retried read and a retried update.

### Pool clear counts during recovery

The [supplemental schedules](mongo80/pool_recovery.py) attach the
pool listener before opening the application client. Keep the setup
client's activity outside that subscription. For the seven
[wait operations](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L2425-L2472)
observe Unknown, then at least one pool clear within the specified
deadlines. Include events already received. Take each exact count
after the last acknowledged write, before closing the application
client. Read the outcome on the setup connection.

| Schedule | Wait for clear | Final count |
| --- | --- | --- |
| Streaming heartbeat with two seconds between writes | No | 0 |
| Zero connect timeout with 750 ms between installation and the next write | No | 0 |
| Established heartbeat interrupted by a command error | Yes | 1 |
| Established heartbeat disconnected or delayed beyond its timeout | Yes | Unspecified |
| Two concurrent finds or inserts with shutdown errors | Yes | 1 |
| Monitor cancellation or six writers sharing one connection | Yes | 1 |

Use the fault-free streaming schedule in `pool-events`. Each of the
other eight runs in `pool-faults` installs its own control after the
first acknowledgment and checks the entry count on cleanup. Preserve
the [C driver programs](#installed-recovery-controls) as the witnesses
for the published server controls. Replacing a connection alone does
not establish that the driver delivered any pool notification.

For the four monitor cases using installed controls, report the
starting and ending cumulative server entries separately from the
counts at the published wait and final assertion sites. Retain only
the counts that the schedule requested. A positive wait can observe
more than one clear. An exact final count has a separate predicate.
The [observer](../../../tests/mongodb/contract/pool_observations.py)
classifies a counter mismatch only after both control replies,
the event or interval conditions, both acknowledgments and the
stored documents pass. A counter mismatch still fails the entire
step. The audit rechecks these counts and rejects a passing record
for the same failed step.

### Pinned router faults

The [targeted operation](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L2037-L2063)
requires a pinned session. The [router histories](mongo80/server_routers.py)
use two private routers and one config shard. First arm a single
ping failure on one router. Ping and disable on the other router.
Require the first router to retain its failure and its own entry
count. Reverse the roles. Only then allow application sessions.

After the first successful transaction statement, bind the nonzero
server ID from the application events and require the session getter
to match it. Use the [C driver's server-specific call](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L2652-L2706)
with primary read preference on admin. Control calls use the
associated client outside the transaction. Interrupt the published
statement or completion on that server only. Check the failed event,
error identity, session pin, transaction number, recovery token,
subsequent completion and visible state as required by each case.
For a socket failure the C driver reports its own diagnostic.

Save the selected server separately. Cleanup must disable that
server's point and observe one additional entry even after the
driver releases the session pin. Two runner examples have identical
inputs to the corresponding pinning cases. Verify the source
equality, retain all four assertion links and execute each distinct
program once. The proof concerns one transaction participant.

## Server-side JavaScript

The [value model](mongo80/terms.py) distinguishes String, Code and
Code With Scope. Code stores a string. A present scope, including an
empty document, selects BSON tag 15. An absent scope selects tag 13.
For the libbson domain, exclude embedded NUL. Include both length words,
the terminated string and the entire scope in the outer length of
tag 15. A read must preserve these tags and any nested integer widths.

The [script model](mongo80/scripting.py) recognizes a fixed set of
functions. It computes the following results directly, without a script
engine. All inputs are small exact integers, and each floating result
is exactly representable. Require numeric equality independent of width.
Other functions are outside the evaluator.

1. With scripting enabled, a top-level `$where` expression or function
   tests each document through `this` or `obj`. Intersect the result
   with the ordinary predicate. Reject scoped Code and nesting under
   `$elemMatch`. The [histories](mongo80/scripting_cases.py) test the
   boundary at one and verify cursor continuation.

   The [available globals](https://www.mongodb.com/docs/v8.0/reference/operator/query/where/#available-javascript-properties-and-functions)
   include `sleep`. Take its millisecond unit from the
   [method table](https://www.mongodb.com/docs/v8.0/reference/method/)
   and its use inside a server predicate from the C driver's
   [pool interruption scenarios](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/interruptInUse-pool-clear.json).
   For one document test a zero wait and a 40 ms wait in both a read
   and a single update. The predicate itself checks that at least
   20 ms elapsed in the second case, allowing clock granularity. No
   cross-machine clock comparison or wall time enters the model.
   With a 40 ms command budget and the published 2,000 ms wait,
   require error 50 before the first match. Check the stored document
   afterwards. Leave invalid arguments and the exact wake-up time open.
2. Apply a `$function` to the evaluated arguments in order. The
   examples implement an integer product and a zero-argument constant.
   Require a String or Code body, an array result for the argument
   expression and the language `js`. Reject use in a collection
   validator. Check the collection name is still available.
3. For `$accumulator`, initialize a partial state per nonempty group
   or bucket. The mean example starts at `(0,0)`, adds `(1,x)` for
   input x, merges by componentwise addition and optionally divides
   total by count. Without finalization, require both state fields.
   With a named key, initialize a weight of two on a preferred key
   and one elsewhere. Sum the products. Reject document-dependent
   initialization in `$bucketAuto`. The scripts are associative under
   merge and independent of row order. No invocation count is assumed.
   Resolve the field in `initArgs` on the group key, as in the
   [release accumulator example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/accumulators/accumulator_js.js#L200-L233).
   With a renamed key the alias supplies the value. The source name
   is absent. A scalar key also exposes no named field. Neither can
   satisfy the strict comparison with the preferred integer. Require
   the unweighted result for both input orders in those cases. Retain
   the original scalar extrapolation as `script.scalar_init`.
   See the [published means](inventory/script_averages.jsonl)
   for the precision limits of the external example.
4. Start a private standalone with `--noscripting`. Each execution
   request above and each `mapReduce` request must fail. Check both
   collections on a rejected replacement, permit storage and retrieval
   of code values as data and require continued ordinary client reads.
   A C command call reports the server error and returns false.

The manual deprecates these three operators in 8.0 and map-reduce in
5.0. General script execution, warning logs and the choice of engine
are outside these examples.

### Map-reduce

For the [map-reduce histories](mongo80/map_reduce.py), let S and D
be distinct source and destination mappings keyed by `_id`. Apply the
query, indexed sort and limit to S in that order. The fixed mapper
reads the current document and emits zero, one or two pairs. For
each emitted key k, sum its values, including any fixed multiplier
from scope, then apply the optional offset once. Call the resulting
mapping R. Reordering partial reductions preserves each sum.

| Output | Required reply on success | Destination after success |
|---|---|---|
| Inline | `results` with one document per key in R, in any order | D |
| New name or replace | `result` names the collection | R |
| Merge | `result` names the collection | D with R overwriting collisions |
| Reduce | `result` names the collection | Union of keys, adding old and new values on collisions |

An explicit destination database requires both database and collection
in the result document. Every case preserves S. With one invalid merge
row, reject the command and preserve D. Explicit validation bypass
permits that row. For recovery, flush, reopen and read back D and S.
Check unscoped Code and String, both `jsMode` settings, ignored verbose
timing, and the prohibition on `afterClusterTime`. The C calls observe
the command arguments, reply and stored rows. A failpoint-induced
write concern error, secondary execution and partial multi-row failure
remain open.

The [option histories](mongo80/map_option_pairs.py) substitute one
generic binary value at a time for the 14 constrained
[`mapReduce` arguments](https://www.mongodb.com/docs/v8.0/reference/command/mapReduce/).
The remaining option, `comment`, accepts any BSON type. For each
malformed request require command failure with a positive code and
nonempty message. The C command must report that same code in its
server error and preserve the submitted argument in the started event.
Apply these additional checks to the same five input rows.

* Filter on positive values, sort by descending `_id` and keep the
  first three. Multiply by three, group and add four per key.
  The results must be 37 for key 2 and 31 for key 3. Ignore order.
  The [release parser tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/map_reduce_parse_test.cpp#L53-L94)
  also motivate removing each required field, adding an unknown
  field and adding an unknown property beside the inline selector.
* The [function error tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/mr/mr_fail_invalid_js.js#L49-L106)
  require failure for a missing nested property in the reducer and
  an incorrect argument count for `emit`. The input includes two
  selected rows for key 2 so the reducer must run.
* With merge output, check both collections before the valid command.
  Key 1 in the destination must still have value 50. After the valid
  command require values 3, 11 and 9 for keys 1 to 3 respectively.
  Key 9 retains value 12. The input must be unchanged at both reads.
* The [8.0.38 declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/map_reduce.idl#L58-L65)
  permits BSON null [for the finalizer](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/map_reduce.idl#L115-L118).
  Require unfinalized sums as with an omitted finalizer. Independently
  apply the manual's narrower JavaScript or string requirement to the
  same raw and C results. An explicit null must survive in the event.

## C application boundary

For a public call a, the [client transition](mongo80/client.py) emits a
predicate on the ordered list of command-started events and a predicate on
the API result. A single call can produce zero, one or several commands.
The C adapter uses error API version 2, a direct connection and disabled
automatic retries for this profile. Application results use libmongoc
field names and widths. The driver may return false for a per-item error
even when the server accepted the command.

The client model reuses the abstract document transitions, with a separate
mapping for counts and event payloads. An upsert that creates one row has
server n equal to one and driver matchedCount equal to zero. A generated
ObjectId is bound from the monitored command and must equal the insertedId
and the value read back. Ordering among fields in the observation predicate
establishes binding scope. All calls in a C history are prepared in advance.
No value from an endpoint is used to author an expectation.

For [collection aggregation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_aggregate.rst#L11-L39)
accept a BSON array or a document with a pipeline array. Move a specified
batch size into the cursor subdocument. On continuation carry the bound
and comment. The public
[option tests](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/aggregate-allowdiskuse.json#L37-L146)
distinguish omission from either value of `allowDiskUse`. Verify the
absence explicitly on the first command when the caller omits it.

The [operator workloads](mongo80/operator_clients.py) take selected
inputs from the formal histories. For each read-only pipeline `P`,
start with a fresh collection `D`. Both forms must produce the event
with `pipeline = P` and an exhausted result satisfying `pipeline(D,P)`
under the same command variables. The final sorted read must still
yield `D`. The driver model recomputes each result independently of
any wire reply predicate. Filters use an ascending identity projection.

For a nonempty array filter list, the [C update helpers](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L1473-L1475)
place that list in `updates[0].arrayFilters` and omit it at command
level. Check one and many, then read back every document. Distinguish
the first matching index, all positions, and filtered positions.
Count changed documents once regardless of how many elements change.
With a second upsert for the same identity, retain the original
`$setOnInsert` value and apply the increment again.

## Command callbacks

The [command monitoring model](mongo80/apm.py) installs started,
succeeded and failed hooks on a single-threaded C client. Destroy
the original table before the first application call. The client
[copies its registrations](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_set_apm_callbacks.rst#L16-L30).
Clear the table after the last observed call and repeat a ping.
The ping succeeds with no command notifications.

For a monitored command, require exactly two ordered events. Check
the [pairing rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L54-L87)
before accepting the call. The [adapter](../../../tests/mongodb/contract/driver_apm.c)
copies values from public getters inside each callback. It records
whether the host and context match the configured endpoint and
registration. No pointer is retained from an event. On this direct
connection the service identifier is absent. The request and
operation identifiers correlate each pair. The server and connection
identifiers remain stable. Check the latter against the
[explicit hello](https://www.mongodb.com/docs/v8.0/reference/command/hello/#mongodb-data-hello.connectionId)
reply across integral BSON widths. Accept nonnegative microsecond
durations without a timing threshold.

The successful insert command containing a duplicate-key write
error must emit a succeeded event. The public insert fails and the
original row remains. A strict rejection of `distinct` requires a
failed event, the server error and the failed reply. These schedules
exclude connection replacement, pooling and load balancing.

The pinned C distribution also publishes these read, connection-id,
redaction and write concern examples in the
[command logging and monitoring directory](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/monitoring).
The [source audit](../../../tests/mongodb/contract/published_monitor.py)
requires byte equality of each complete file and a review for every
index before sharing an existing history. Each source retains its own
assertion locations and gates. The 16 applicable copies add no new
executions. The pre-4.2 connection-id case stays version gated.

The [monitored read inputs](inventory/monitored_reads.jsonl) cover
the five applicable [find examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command_monitoring/unified/find.json)
and the [connection-id example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command_monitoring/unified/server-connection-id.json).
The latter binds the generated ObjectId on insert and checks its
presence after a rejected read. A boolean value for `$or` violates
the array requirement. Require a server failure with no rows, and
the same code on the event error, event reply and cursor error.
The published example leaves the code unspecified.

For a continuation, bind the initial cursor id, require it on
`getMore` and check both batches against the ordered query result.
The request ids pair individual commands. The operation id spans
both commands. The bounded projection example first proves uniqueness
of the sort keys and uses the published six-second time budget.
The five-row `returnKey` and `showRecordId` example projects the
primary index keys in ascending order. This case sends no hint and
does not settle which access path other plans should choose.

### Monitored writes

The [13 inputs](inventory/monitored_writes.jsonl) contain only a suite
name, index, seed documents and operation arguments from the pinned
[C monitoring examples](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/monitoring).
The [model](mongo80/monitored_writes.py) seeds an isolated collection
before installing callbacks and identifies its connection with hello.
For each one-item operation, require exactly one started event and one
succeeded event. The [driver requirements](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L72-L98)
classify a successful command with an item error as a command success.
Observe the OP_MSG document sequence as an ordered array. Extra root
fields are permitted. The nested write statement is closed. Optional
false defaults can be absent. An integer upsert key must preserve its
BSON type in both the command reply and the public C result.

For duplicate keys, an unsupported modifier and an unsupported selector,
require zero accepted writes and one item error at index zero. The
public call must fail with a server error. Correlate the numeric code
with the item error without guessing a code for an unsupported operator.
The following sorted read is outside the published event sequence.
Require the seed rows unchanged on failure. For an unsorted single
write, enumerate each matching document as the possible sole target.
Keep the original predicate on the wire. The callback batch and the
public cursor must identify the same complete outcome. Multiple writes
apply to the entire matching set. This group excludes batching, retries
and concurrent writers.

### Monitored batches

The [four command programs](inventory/monitored_batches.jsonl) use
the same callback accessors. A database ping has one event pair.
The ordered collection bulk sends an insert followed by an update.
Each command has its own pair with a matching request id. The
[operation id](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L83-L87)
is shared across both pairs. The public result must account for
both writes.

For the two unordered programs, preserve the source of `w: 0`.
The collection bulk inherits its collection setting. The client bulk
inherits a URI option. Seed that fixture with an explicit acknowledged
write before the monitored window. The [synthetic reply](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cluster.c#L653-L679)
contains only `ok: 1`. The collection call yields a server id and an
empty reply. The client call has neither a result nor an exception.
The C unified projection has no fields, as permitted by the example.

The source allows extra events after the bulk. Check the next find
separately on the same connection. For the collection example require
the unaffected seed to remain visible. The client example specifies
all four documents in order. The [state model](mongo80/monitored_batches.py)
requires that the two possible write orders have the same effect
before checking this particular readback. Unacknowledged dispatch
alone establishes no such guarantee.

### Structured command logs

The [logging specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/logging/logging.md)
and [command fields](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L365-L425)
govern the [handler model](mongo80/command_logs.py). The
[input rows](inventory/command_logs.jsonl) contain only published
operations and fixtures. Install a debug command handler on the
single-threaded client. Check the level and 4,096-byte document
setting. Destroy the caller's options before logging to exercise
the [client's copy](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_set_structured_log_opts.rst#L15-L26).
Hold the callback context until the client has finished using it.

The [adapter](../../../tests/mongodb/contract/driver_logging.c) captures
level and component values and names, message text and BSON fields
inside the callback. Each operation supplies two ordered observations,
the application events and the structured logs. Within the operation
require the same request, operation and server connection identifiers.
The application event can express a request id in a wider integer
type. The host must be nonempty and the port positive. Require the
database and command names, no service id and a finite nonnegative
duration on completion. A rejected find supplies an error document.
Each message retains the original Extended JSON string when present.
Parse small complete strings for the published document predicates.
The synthetic unacknowledged reply has exactly one field. For a
generated key, read back the inserted document after disabling logs.

For the [operation id cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/logging/operation-id.json)
check silence while building and releasing the collection bulk.
Its insert and delete are separate commands with one shared operation
id. Only the newly generated document matches the delete. An invalid
update pipeline has a started and a failed record with the same
operation id. Correlate the server error with the failed callback
and the public bulk call. The numeric error code stays unspecified.

This window excludes client setup and teardown. It makes no claim
about discovery traffic, truncation, non-command components or pooled
clients. A driver connection identifier requires its own evidence.
The [pinned runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L68-L76)
skips tests requiring this identifier.

The [driver id examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/logging/driver-connection-id.json)
share the ping and rejected find inputs. Verify the setup and arguments
before sharing their histories. The published examples require the
driver identifier in both messages. The C runner excludes them because
it lacks connection pool monitoring. Require the preceding command
checks and an integral identifier if present. The C observations
alone are partial. A positive server identifier supplies no evidence
about the driver's identifier.

### Public log identifiers

The [eight supplemental programs](mongo80/pool_logs.py) use the
[public Python logger](https://www.mongodb.com/docs/languages/python/pymongo-driver/current/monitoring-and-logging/logging/)
to observe the fields required by the original driver examples.
Subscribe to the requested component at debug level. Keep records
belonging to the topology in the opening event. Exclude the setup
client and restore the logger even on failure.

For each command require one checkout and a debug start and finish
with the same integer driver connection ID. Require ping to succeed
and the malformed find to return a server error. Close the observation
window before client teardown. Count extra messages as failures.

For each topology wait for the published heartbeat callbacks, close
the client and read the required [prefix after exclusions](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L1263-L1280).
Require the driver ID on the heartbeat messages. On success require
the server ID as well and parse the JSON reply. On failure require
the failure field. Install the published application filter on a
private deployment for the failure cases. After the monitor closes,
require an increase in server entries when disabling the point.
These programs supply the connection ID fields and enclosing message
groups. Preserve the C driver observations and its runner exclusions.

### Discovery and application logs

The [two discovery programs](mongo80/discovery_logs.py) install log and
event observers before the first connection. The C driver must report
one non-awaited heartbeat with the advertised 8.0 wire version, then
the change from Unknown to Standalone. Check the callback context and
seed host in each case. Copy the reply and read the borrowed server
description types while the callbacks are active. Use the driver's
[discovery event definitions](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring-logging-and-monitoring.md#L126-L161).

In one program the first application ping opens the connection. In
the other, read selection triggers discovery before ping. Selection,
id lookup and description release must produce zero command messages.
Only the ping may appear in the command events and logs. This tests the
[exclusion of handshake and heartbeat messages](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L355-L362).
The server change callback witnesses the published description wait.
For the two lifecycle waits in the first program, the
[pool observer](mongo80/pool_supplement.py) subscribes before the
ping. Require creation and readiness in order on one connection,
followed by checkout and return of that connection. The ping result
and the heartbeat cannot substitute for either notification.

### Explicit load balancing on an ordinary endpoint

The [ordinary connection model](mongo80/ordinary_connection.py)
applies both [published options](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/load_balancers/non-lb-connection-establishment.json)
to one standalone and one router independently. The ledger links each
case to its standalone history. The router repeats the same obligations
in a second eligible topology. Both endpoints lack a service identifier.

The raw probe sends `hello` with `loadBalanced: true` on a new
connection. An ordinary server answers with the [role and wire
version](https://www.mongodb.com/docs/v8.0/reference/command/hello/)
of the endpoint and omits `serviceId`. A server command error
prevents the driver from performing the service identity check.

With `loadBalanced=true`, [connection establishment](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/load-balancers/load-balancers.md#L127-L152)
requires a single OP_MSG hello carrying the boolean true. Require
the [public C error](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cluster.c#L2262-L2274)
for a missing service identifier, its diagnostic and no ping event
or wire ping. With `loadBalanced=false`, the [unversioned scanner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-scanner.c#L348-L360)
uses the legacy handshake and omits the field. Require one wire ping,
its command event and a successful reply. These cases leave a live
load balancer, service identifiers, generation changes and connection
pinning open.

### Load balanced C cursors

The [cursor windows](mongo80/balanced_cursors.py) use a single
libmongoc client at a listener backed by two routers. On a healthy
connection, bind the service ObjectId, server identifier and server
connection identifier in the explicit greeting callbacks. Check the
connection identifier against the greeting reply. Require the same
identifiers on every later command pair in the window. The
[pinning requirements](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/load-balancers/load-balancers.md#L154-L178)
apply to a live cursor. Reuse on a healthy single C client after it
closes is a separate property of these examples.

Use ordered documents and batches of two. For one, three and five rows,
read until next returns false. Require a zero server cursor on the
partial final batch. For early destruction stop after one or two of
three rows, or three of five. Bind the live cursor in the find reply.
Require each getter, getMore and killCursors request to agree. The
continuations keep the find operation identifier. Getters, buffered
rows and drained destruction have no callbacks. For a
[live id at destruction](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L608-L623),
check both callbacks including the killed id and the three empty
result arrays. Read every original row afterwards. These controls give
no evidence of the pool count during a failing getMore.

#### Connection loss and cursor cleanup

Use the [three public C driver failure inputs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/load_balancers/cursors.json#L379-L817)
in separate C schedules. Route the load balanced listener to one
private router. Arm and disable failCommand on the same client outside
the callback window. Require one activation even if the command errors.

* For a network error during getMore, require false from next, no
  document, a failed command callback and a local error. Destroy the
  cursor without a kill or a reconnect for cleanup.
* Drop the connection during killCursors after reading one row.
  The destructor has no result. Inspect its failed command callback.
* Return code 7 for getMore. Require the server code and message in
  both error accessors, no row and a local error. Release the live
  cursor on the original connection. Check the killed identifier.

On the final ordered read require the original logical server and
service. Require a new positive server connection id after either
socket loss and the original one after a command rejection. Keep the
check of the read and the activation counter independent of the
comparison on the failed command. A complete native batch is required
before any such later observation can be scored.

### Initial monitor recovery

The [recovery model](mongo80/monitor_recovery.py) creates an empty
private collection, then borrows a client from a new pool. An
application-specific relay interrupts a finite number of initial
greetings by closing, delaying or returning a command error.
Check each delay with a monotonic clock. Require a public change
to Unknown before the operation and a successful discovery before
return. [Monitoring error handling](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md#L495-L522)
governs recovery. Check the complete inserted pair in the command
callback, its acknowledgment, and a sorted readback on an independent
client after the pool closes. Use the [installed recovery controls](#installed-recovery-controls)
to verify the server-side installation separately.

The [streaming timeout case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/hello-timeout.json#L348-L514)
requires two seconds between writes. A 250 ms connection timeout is
shorter than the 500 ms heartbeat period. Check for an awaited heartbeat,
no server change to Unknown and the same application socket for both
writes. The monitor can receive multiple replies to an awaitable hello.
The relay forwards them unchanged. The [separate listener](#pool-clear-counts-during-recovery)
checks for the absence of a pool clear.

### Established monitor recovery

After the first insert reply, interrupt a streamed heartbeat. The
[command error case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/hello-command-error.json#L165-L374)
correlates the injected error to the previous reply in the stream.
For each error schedule require a transition to Unknown and a
replacement connection for the second batch. Count each fault and
check all four documents after pool destruction. Only the first
interruption must occur on the stream. Subsequent faults may affect
new greetings during recovery.

For [zero connection timeout](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/connectTimeoutMS.json#L1-L221)
wait 750 ms and observe at least one 550 ms delay, no Unknown
transition and the same write socket. The [C driver option reader](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-uri.c#L3166-L3193)
can substitute a default for zero. This finite interval cannot
establish an unlimited timeout.

### Application socket errors

On an established connection, [discovery rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring.md#L1154-L1176)
distinguish a failed connection from a slow operation. For a disconnect
on the first find or insert, require one change to Unknown before
the recovery write. Keep both retries disabled. For a
[delayed find](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/find-network-timeout-error.json#L1-L199),
use a 250 ms socket timeout and hold the request for at least 500 ms.
Require a stream error without a change to Unknown.

In either case [libmongoc closes the affected socket](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cluster.c#L153-L170).
Record the command name and connection for each attempt and require
the next insert on a different connection. Seed and read back on
independent clients. A batch interrupted before dispatch must be
absent. Socket replacement occurs even on an ordinary application
timeout. The [supplemental observer](mongo80/pool_supplement.py)
waits for a clear after a dropped connection and counts exactly one
after the recovery write. Count zero after a timeout on an established
socket. For the dropped find with two explicit pool waits, require
exactly one clear followed by one checkin. Include events recorded
before each wait and enforce the [ten-second wait limit](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L2425-L2437).

### Handshake errors on checkout

Use a polling monitor for a private standalone or an initialized
replica member. Wait for Standalone or RSPrimary. A heartbeat period
of 1,000,000 ms separates the initial discovery from its next poll.
The [C topology observer](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-background-monitoring.c#L100-L111)
starts a separate round-trip-time monitor when a topology version
is present. Hold the insert until that second connection completes
its [initial poll](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-server-monitor.c#L1289-L1304).
Close or delay the application greeting on the third connection.
Write retries are disabled. Require exactly three connections,
no insert command and an unchanged collection. A fourth connection
fails the case, so a retry cannot escape the published fault.

The [connection pool requirements](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-monitoring-and-pooling/connection-monitoring-and-pooling.md#L265-L274)
require both overload and retryable labels on these errors. Check the
set in the public insert reply. Require no transition to Unknown
under the [discovery exception](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring.md#L1052-L1062).
The supplemental public observer arms the greeting fault only after
initial discovery and checks both labels through the public error API.
For the published empty pool-clear group require a ready pool,
one failed application handshake, no dispatched insert and no clears
before the client closes. Read back the seed on a different client.

### Simultaneous shutdown errors

The [find](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/find-shutdown-error.json)
and [insert](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/insert-shutdown-error.json)
programs run two workers after the first acknowledged insert. Each
borrows a separate client from the same pool. Associate callbacks
with their own worker and wait at most ten seconds per join. The
relay holds both requests at a barrier before delaying each at least
500 ms and sending code 91. Require two distinct sockets, two server
errors and a single change to Unknown. A second error from a
[stale generation](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring.md#L1001-L1006)
must leave the topology alone.

Require a successful recovery write on a third application socket.
Independent readback must contain exactly keys 1 and 4.
Require the [separate listener](#pool-clear-counts-during-recovery)
for the pool clear count and the [installed control](#installed-recovery-controls)
for the server fault.

### Monitor cancellation during write retry

On the private replica, wait for an outstanding awaitable hello
before closing the application socket on the second insert. The
[cancellation rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md#L475-L478)
requires the driver to cancel the active check and close that
monitor connection. Record client-side EOF or a reset on the
original monitoring socket. Require it after the injected failure
and before the retry arrives. A close during pool teardown is too late.

Use the [retryable write model](mongo80/retry_writes.py) to bind
session UUIDs and transaction numbers. The two attempts for key 2
must use the same identity on separate application connections.
Check the public inserted identifiers for keys 2 and 3, one
transition to Unknown and independent readback of keys 1 through 3.
This covers the [replica case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/cancel-server-check.json).
Use the [pool observer](#pool-clear-counts-during-recovery) to count
clears in the replica case. Cancellation in a routed deployment remains open.

### Waiters during a connection failure

The [six-worker program](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/pool-cleared-error.json)
limits the pool to one client. After the seed write, verify that
an extra nonblocking checkout fails. Five workers each announce
their call to [blocking checkout](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_pool_pop.rst#L14-L18)
before the holder begins its write. Delay that write by at least
100 ms and close the connection before dispatch. The holder must
repeat the same numbered write once and return its client. Check
the other five results by worker identity without prescribing
their order of checkout.

Require a single change to Unknown. Observe the seed and the failed
attempt on one socket, followed by the retry, five waiting writes
and a final write on its replacement. Check keys 1 through 8 with
an independent client. The C client pool exposes blocking checkout,
but provides no direct observation of an internal PoolClearedError
or the number of CMAP pool-clear notifications.

### Rediscovery after primary stepdown

Use three fresh voters per `primary-change` history. Start a
[pooled client](mongo80/primary_change.py) with a 60 second heartbeat,
a 5 second selection timeout and majority write concern. Record the
primary's pool-local server ID in the first insert event and match
it against the latest topology callback after the write. The topology
must be ReplicaSetWithPrimary. Compare identifiers only within
this pool. The [opaque server ID](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_server_description_id.rst#L18-L23)
and the replica configuration member number have independent
namespaces and can have equal numeric values.

Using a separate client, [unfreeze a secondary](https://www.mongodb.com/docs/v8.0/reference/command/replSetFreeze/)
and request unforced stepdown on the primary. The original pool has
[15 seconds](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L2522-L2539)
to report a primary with a different server ID. Check that the second
batch goes to that server. A fresh client must read all six keys.
The [public observer](mongo80/pool_supplement.py) executes the
equal-period case separately. A passive topology listener records
the primary before and after stepdown. Both must belong to the
three private members. Match the two insert destinations to the
recorded primaries and count zero pool clears from construction
through the second write. Count no setup events.

The
[8.0 command manual](https://www.mongodb.com/docs/v8.0/reference/command/replSetStepDown/)
requires a stepdown period longer than the secondary catch-up period.
The [published driver example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/rediscover-quickly-after-step-down.json#L120-L158)
uses 30 seconds for each and expects success. The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/stepdown_needs_majority.js#L24-L33)
also allow equality with caught-up electable secondaries. A longer catch-up
period or a string value must fail with [codes 2 and 14](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/stepdown_catch_up_opt.js#L21-L43)
respectively, leaving the same writable primary. An independent manual case
uses 31 seconds for stepdown and 30 seconds for catch-up. Only
the equal-period case is counted as the published witness.

### Background pool creation and interruption

The [pool model](mongo80/pool_events.py) uses a single application
borrower and a polling monitor. A newly discovered server makes
the pool ready. Another successful check cannot repeat that event
until a clear pauses the pool. A [clear](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-monitoring-and-pooling/connection-monitoring-and-pooling.md#L666-L693)
advances the generation. Returning a connection from an older
generation produces a check-in and a close.

The [population programs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/minPoolSize-error.json)
arm a private relay before discovery. A shutdown error after three
successful handshakes must yield an unknown server, a clear and a
failed ping. After disabling the fault, require a successful ping and
a second ready event. In the two backpressure examples close the
handshake after the first greeting with only one connection being
established at a time. Require a closed connection. One program
checks zero clears and the other checks that discovery remains stable.

The [interruption programs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/interruptInUse-pool-clear.json)
first write a known key. Dispatch the published find or update on
another thread, then delay four greetings by 1,500 milliseconds
each. Require a monitor timeout during the application operation
and a [clear with interruption enabled](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md#L498-L511).
Check matching checkout, check-in and close identities. With retries
disabled require the read to fail. With the corresponding policy
enabled require one new checkout, a different connection and one
successful retry. Verify command event order and independently
read back the final collection.

The C runner skips these examples. The supplemental driver observes
public events on a single direct seed. The relay limits the delay
to the first four matching greetings during the operation. Each
fault installation remains partial because the relay cannot attest
to a server-side failpoint. See the [separate gate](README.md#pool-events).

### Socket timeout restoration

The [timeout programs](mongo80/socket_timeouts.py) start with a private
standalone, a ten-second URI timeout and application retries disabled.
Read the topology version from an explicit `hello`. Use only the bound
process identifier and counter in later [awaitable calls](https://specifications.readthedocs.io/en/latest/server-discovery-and-monitoring/server-monitoring/).
The topology must stay stable throughout.

* Use the [C setter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_set_sockettimeoutms.rst#L10-L22)
  to set a 100 ms timeout. Either wait immediately or replace that
  setting before the next I/O. The short read of a 700 ms await must
  fail with a stream socket error. Require at least 90 ms on a monotonic
  clock and exactly one application command event.
* On a single client set a 3,000 ms timeout. On a pool of capacity
  one, return the borrower and verify that the next checkout reuses
  its address. Keep the address private. Issue no further setter on
  that borrower. The [pool must restore its URI setting](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-client-pool.c#L437-L460).
* A subsequent 700 ms await must succeed after at least 690 ms and
  return the same topology version. The timing tolerance covers timer
  granularity. This is a bounded check of effective timeout behavior.
  It cannot establish the exact stored value or an upper latency limit.

### Borrowing and configuring pooled clients

The [pool programs](mongo80/pool_settings.py) use one private standalone
seed and model a set of live borrower slots, a capacity, a bit recording
any prior successful checkout and an optional Stable API declaration.
The pool owns copies of its URI, callbacks and API options. Release
each source object as soon as the corresponding call permits it.

1. Set the [maximum](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_pool_max_size.rst#L11-L25)
   before checkout. For these schedules the maximum only grows.
   A nonblocking checkout in an unused slot succeeds exactly when
   the number of live borrowers is below the limit. Each new handle
   must differ from every live handle. Reject a second return.
   Once a borrower returns, its handle can be reused. Destroy the
   pool only when the set is empty. The test timeout bounds the
   entire program and gives no per-call latency guarantee.
2. A [declaration](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-pool.c#L671-L696)
   made before the first checkout succeeds once. An earlier declaration
   takes precedence over the late-setting error. Check the error domain,
   code and a nonempty message. Neither failure changes the stored value.
   On each application ping require a single started event, the expected
   optional fields and success. Missing flags and explicit false differ.
3. Apply the [application name limit](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-handshake.c#L964-L966)
   in bytes. Exercise empty and delimited wrapper fields on the pool and
   reject both setters through a borrowed client. Check the return values.
   Propagation of wrapper fields to new connections needs its own check.

### Initial pool state

The [unused client example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/assertNumberConnectionsCheckedOut.json#L1-L27)
requires zero checked-out connections. The C runner
[skips this assertion](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L3456-L3466).
The adapter constructs a new libmongoc pool with one isolated
loopback seed, never borrows a client, then destroys the pool.
Require success, no started commands and no pending connection
on the listener. This local check covers the initial state only.
The local check alone is partial. In the separate pool suite,
track the [event counter](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L412-L416)
from client creation. Take the idle snapshot first. Then prove that
the same listener observes a checkout and checkin on one control
ping with matching connection IDs. Require zero outstanding before
and after the control.

### Application greeting visibility

The [four greeting programs](mongo80/runner_sensitive.py) use three
independent unauthenticated clients. Each issues the same command
sequence with the spelling in the [published operations](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/observeSensitiveCommands.json#L165-L706).
An inert speculative marker selects the sensitive variant. Require
a successful application reply with the public role flag. In that
variant, require the driver's started command and succeeded reply
to be empty documents. For a plain greeting require both bodies,
including the original command spelling and the appropriate role flag.
Correlate callbacks within each client.

Apply the [runner visibility rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3099-L3104)
to each actual callback. The adapter implements the
[C runner filter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/entity-map.c#L409-L411)
over these payloads. Only the client with explicit opt-in observes
the redacted pair. Both an omitted option and explicit false require
empty event groups. All three clients observe ordinary pairs in order.
No credential is sent and these examples make no authentication claim.

### Unified runner event groups

The [runner programs](mongo80/runner_cases.py) separate setup from
monitored operations. Compare actual command events in order. Match
the whole sequence unless the published group explicitly permits
[extra events](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L982-L1000).
Then require its prefix. The default event type is command.
CMAP and command groups have independent verdicts. A successful
insert cannot establish an unobserved connection event.

The [supplemental programs](mongo80/pool_supplement.py) repeat the
three insert subscriptions on fresh clients. For the full event
list match readiness, checkout and checkin on the same connection.
For the two channel selections observe readiness separately and
check the started insert, its namespace and documents. Preserve
the implicit command channel when the group omits its type.
The source index stores each supplemental history and its exact
assertion paths under `poolObserver`. The primary history and
its `checked` list still describe only the C program.

The duplicate-key case observes the second submission while
[ignoring its result and error](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L4257-L4268).
The first insert still requires acknowledgment. For the legacy
1.2 event entity, copy the requested callbacks during the find
and check both request IDs against the public command callbacks.
This covers the named event array and result. The complete historical
serialization format remains open.

The [distinct cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1951-L1974)
pass a string or a document as an option on the C read command.
Observe the option in the transmitted command and check the
published result on the three numeric keys. Other datasets have
no ordering guarantee from this fixture.

For the [cursor entity](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/entity-find-cursor.json)
prime the find at batch size two. The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1761-L1777)
retains its first result. Check it with the current-row accessor
before advancing again. The second row comes from the same batch.
The third requires getMore. Destroy the handle before consuming
the remaining rows. Match the three command starts and their
successful callbacks. Use the first live int64 cursor ID for both
getMore and killCursors. Verify the returned killed ID when present.

The [failed find](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-command-monitoring.json#L182-L223)
checks the started and failed callbacks for the invalid logical
filter, an empty row list and a consistent server error code. Its
companion successful example targets versions through 4.4.

### Runner CRUD results

The [CRUD examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-crud.json)
use the [C runner's result conversion](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/result.c#L135-L224).
For a mixed ordered batch require all five write counters and
the upserted identifier at its original model position. The bulk
projection omits the optional inserted ID map.

For the unordered insert, the two competing inputs have identical
contents. Evaluate all six orders. Exactly one of the two original
duplicate positions must have a key error, and the third insert
must succeed. Verify the two successful inserts in the public reply
and read the three stored documents. The runner's partial result
reports zero for the unrelated counts and an empty upserted ID map.
An operator in a replacement document fails before any command.
For the writing pipeline seed an empty destination and check both
the inherited majority read concern and the final contents. Keep
the admin session projection on its own refreshed session store.

### Runner retry and transaction examples

The [runner retry model](mongo80/runner_retries.py) uses two client
configurations. Use the one named by the operation to decide whether
to retry and which client's events to audit. In the
[disabled read](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-retryable-reads.json#L275-L324),
client0 requests the interruption and client1 executes the find.
Supply the interruption at the relay. Count only the starts of the
operation under test. On listDatabases, require successful exhaustion
without constraining other databases present in the deployment.

For [inserts](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-retryable-writes.json#L261-L491),
distinguish a rejected ordered batch, a disconnection with retryWrites
disabled and an acknowledgment error on both attempts. Only the last
schedule forwards both attempts. Check the receipts before appending
the errors and check the visible documents after the final C result.
The relay leaves server failpoint administration unverified.

The three preimage examples and two
[sharded transaction examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-transactions-mongos-pin-auto.json)
reuse existing programs after checking the fixture, actors and compiled
inputs. Audit their assertions separately. In particular, an object
recovery token must refer to the bound document from the first insert.
An unrelated document would fail even if its BSON type matched.

### Structured topology logs

The [topology logger](mongo80/topology_logs.py) observes a pool
from setup through destruction. For each standalone, two-router
or replica set lifecycle apply only the published debug exclusions.
Check the complete remaining sequence, including the final change
and stop. Require the same topology ID as the opening callback.
For heartbeat examples require the published prefix and independently
wait for a matching public callback count. A successful heartbeat
must report an address, awaited status, nonnegative duration and a
JSON reply with a successful status.

[Connection identifiers](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring-logging-and-monitoring.md#L398-L410)
are checked when available. The [C runner exclusions](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L72-L76)
identify a missing driver connection identifier. The logger uses the
[initial monitor description](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-server-monitor.c#L201-L210)
which can [omit an unknown server connection identifier](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-server-description.c#L1308-L1315).
Use the [public log programs](#public-log-identifiers) for presence
assertions and their enclosing groups. The unrelated log entries
retain their own status.

[Three failed heartbeat programs](mongo80/heartbeat_outage.py)
close every matching greeting on one or three private seeds. Require
a non-awaited failure callback and the published debug prefix with
failure details. The listeners validate the application name on each
greeting. They cannot establish a live topology. Use the
[server controls](mongo80/server_discovery.py) to check installation.

### Background heartbeat modes

The [four ordinary 8.0 programs](mongo80/heartbeat_modes.py) use
pooled monitoring on a standalone. A child process omits the environment
variables used by the [C environment detector](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-handshake.c#L436-L454).
The [C runner exclusion](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L106-L107)
remains visible. This adapter registers public background heartbeat
callbacks on a pool before checkout.

For [auto, stream and poll](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md#L71-L97)
check a successful ping and the exact first three callbacks. The
initial start and success are non-awaited. The next start must be
awaited in auto and stream mode, and non-awaited in poll mode. Only
the suffix may be ignored. The [long polling case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/serverMonitoringMode.json#L449-L512)
uses a frequency of one million milliseconds. Wait for the first
success, then observe at least 500 milliseconds on a monotonic clock.
Require exactly one start up to that point. The condition wait releases
the callback lock throughout the observation interval.

### Topology callback lifetime

Each [lifecycle](mongo80/topology_events.py) registers callbacks before
the first checkout. It stores a copy of the topology identifier on
opening. [Discovery and monitoring](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring-logging-and-monitoring.md#L91-L134)
requires that identifier throughout the lifetime. Capture the previous
and next topology types on every change. The standalone, two routers
and three-member set require two, three and four changes respectively
before shutdown. The order of replica set responses can vary. Require
continuity and a primary before shutdown. Return the borrowed client
and destroy the pool. The [final callbacks](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology.c#L713-L729)
must report a change to Unknown followed by closure. Reject gaps,
extra transitions, reordered callbacks and an identity change.

The [C runner exclusion](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L141-L142)
concerns the initial state for an implicit single-host URI. These
histories set `directConnection=false` explicitly, selecting the
[discovery path](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology.c#L609-L630)
even with one seed. The load-balanced lifecycle is gated separately.

### Direct discovery callbacks

The [direct client histories](mongo80/discovery_callbacks.py) install all
nine topology, server and heartbeat callbacks on a fresh Stable API v1
client. Destroy the source table before selecting the single standalone
seed. Capture the original context and seed address by value and bind
one topology identifier across opening, all changes and shutdown. Use
separate clients for read and write selection.

1. [Open the topology](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-description-apm.c#L108-L140),
   report Unknown to Single and open the server. Start one non-awaited
   heartbeat. On success, require the 8.0 wire version, a change from
   Unknown to Standalone and a Single to Single topology update.
   Reading the selected server ID and releasing its handle are quiet.
2. In the interrupted histories a private relay closes the first
   OP_MSG `hello` before forwarding it. Check the [failed heartbeat](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-scanner.c#L1181-L1192)
   for the client domain, stream connect code, diagnostic text and
   nonnegative duration. The new error changes the description while
   the server stays Unknown and the topology stays Single. Selection
   must fail. This case tests the driver's response to connection loss.
   It provides no evidence of server processing.
3. In both paths, [client destruction](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology.c#L708-L729)
   must close the server, report Single to Unknown and close the
   topology, in order. Copy each borrowed description's type during
   its callback. Check every event in the call that emitted it.

### Owned topology descriptions

The [copy histories](mongo80/topology_snapshots.py) use the same three
discovery profiles. A change event [lends its description](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_apm_topology_changed_get_new_description.rst)
only for the callback. Take separate [deep copies](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_topology_description_new_copy.rst)
on the first change and after each initial seed has answered. Issue a
monitored ping and return the borrower. Inspect both copies during the
closure callback. Release the server arrays there and the two owned
descriptions separately after destroying the pool.

The opening copy has no known members, reader or writer. It has type
`ReplicaSetNoPrimary` for the named set and `Unknown` otherwise.
The second has a standalone, two routers, or one primary and two
secondaries in any order. Require a writer and a reader with default or
secondary preference. Under [the C read filter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_topology_description_has_readable_server.rst),
a tag absent from all members rules out strict secondary reads on the set.
Secondary preferred may fall back to the primary. The standalone and
routers ignore these tags. The checks cover a healthy initial discovery.
Election and outage transitions have their own programs.

### Server selection logs

The [pool model](mongo80/selection_logs.py) borrows one client from a
[fresh pool](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-pool.c#L576-L644)
after installing both observers. The adapter copies each public
description inside its callback. A monotonic ten-second harness deadline
bounds discovery. Reaching it without the required events fails the
history. The [published cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_selection/logging/)
require two topology changes for a standalone or one router and four
for the three-member set. Require evidence of a writable server before
issuing the application operation. The pool returns the client and
shuts down its monitors before the callback storage is released.

Each successful selection produces two debug entries. Check the
[message fields](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection.md#L982-L1083)
including operation, selector, topology and selected host and port.
Bind the operation identifier from the command-started callback and
require that same identifier in both messages. Check the generated
ObjectId and the public result independently for the insert, collection
bulk and client bulk interfaces.

The [tagged secondary read](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_selection/logging/replica-set.json#L137-L228)
has no eligible member. Require an initial debug entry, one
informational wait with remaining time, then a debug failure. Every
entry must retain the secondary mode and requested tag set. A
[selection timeout](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology.c#L1360-L1427)
must expose the public selection error and yield no command callback
or rows. The two-second client timeout is independent of the harness
deadline.

Four [private discovery programs](mongo80/selection_outage.py)
exercise the [unreachable-server inputs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_selection/logging/operation-id.json#L121-L230).
The peer validates the application name on every greeting and closes
without replying. A public server-description change to Unknown must
precede the operation. Require the same operation ID on start, wait and
failure. Each API must return a selection error without a command event.
The client bulk also has no result or per-write error. These programs
cannot install a server failpoint or verify a running router. Keep each
fault installation partial.

### Private log redaction

The [published redaction suite](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/logging/redacted-commands.json)
supplies 14 applicable cases. The two earlier getnonce cases stay
version gated. The [closed scripts](mongo80/private_logs.py) exercise
the real C driver and a private loopback peer. They are ineligible for
deployment runs. Subjects, string payloads and password strings use
inert markers. Preserve the BSON shapes and command names separately
for server errors and network loss. Require the published application
name during handshake.

For each sensitive command, require an empty logged command document.
The peer receives the complete marker-bearing document. For a server
error, retain the scripted code, code name and labels in the failure
record. Reject any extra member, including the error text and a
synthetic private detail. The public C call must still receive the
error. For a network error, close the socket after receiving the
command. Require a local failure with a message, domain and code.

For the five installation assertions, run the [control programs](mongo80/server_log_controls.py)
on separate private standalone processes. Preserve each published
control document and application name. Preserve command field order,
names and BSON types, including the required
[user](https://www.mongodb.com/docs/v8.0/reference/command/createUser/)
and [update target](https://www.mongodb.com/docs/v8.0/reference/command/updateUser/)
strings. Use an inert subject and encoded marker, conversation zero
and a role-free disposable account with a runtime-only password.
No credential appears in a history or report. These command shapes
come from the network error examples. A command name alone lacks
the required arguments and need not reach the configured failure.
Require a redacted start, a socket failure for the same request ID
and one additional server entry at cleanup. Keep the operation and
structured log assertions on the marker-bearing peer programs.

In the greeting cases, require empty logged command and reply documents
when speculative authentication is present. In the plain controls,
require the original spelling and the writable role. Apply the
[redaction rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L131-L166)
to both the original log strings and their parsed documents.

### Private monitoring peers

The [visibility programs](mongo80/private_events.py) select only the
start and success hooks requested by the nine applicable
[redaction examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command_monitoring/unified/redacted-commands.json).
Check the inert request fields on the peer socket. Rebind the sample
certificate subject to a private name. No password or certificate is
used. For the sensitive command names require an empty command
document. For an application hello with speculative authentication
require both event documents to be empty. This includes both legacy
spellings. In their plain controls the command and writable role
remain visible. Failed-event redaction needs a separate program.

The [write concern peer](mongo80/monitored_concern.py) scripts
the [published fault](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command_monitoring/unified/writeConcernError.json).
An insert succeeds with a retryable acknowledgement error. A second
attempt uses the same session, transaction number, operation id
and document. Both commands succeed from the monitoring perspective.
The first event carries the write concern error, the second omits
it and the public call reports one inserted document. Require the
same session in the final cleanup.

Apply [discovery error handling](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring.md#L1022-L1044)
to the embedded write concern error. Its code 91 signals a shutdown.
The [driver retires the connection](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cluster.c#L106-L122).
Require EOF, a fresh handshake and a new connection id before the
retry. The callbacks for each attempt must identify its connection.
This checks the client protocol only. No server failpoint is installed.

### Handshake metadata

On a direct, nonpooled client, [append metadata](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_append_metadata.rst)
affects future connections. The [published sequence](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/mongodb-handshake/metadata-not-propagated.json)
has two successful pings separated by an append. The [model](mongo80/client_metadata.py)
requires one initial handshake, both pings on that connection and no
other application messages. Check both successful callbacks against
the connection id supplied by the peer. The socket observes connection
creation and closure.

Repeat the two pings and the same metadata append under the public
[pool listener](https://pymongo.readthedocs.io/en/4.20.3/api/pymongo/monitoring.html).
Require exactly one connection-created notification, readiness and
two checkout and return pairs for that connection with no close before
the snapshot. The listener supplies a separate witness for the
published pool event group. It makes no claim about C callback delivery.

For a new connection, check the driver name and version, OS type,
supplied platform text, application name and 512-byte bound including
all BSON overhead in the client subdocument. A name set before connection
may occupy up to 128 UTF-8 bytes. Reject an attempt to replace it or set
it after connection. Use the C delimiter ` / ` and reject it inside
an input field. Reject empty wrapper names.

Late name assignment needs source review. The [setter contract](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_set_appname.rst)
requires rejection after the first handshake. Its [state check](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology.c#L1545-L1554)
uses the background scanner flag. Only [pool monitoring](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-background-monitoring.c#L116-L137)
sets that flag. A direct connection completes discovery without it.
Keep the documented return value mandatory.

Apply the [driver rules for metadata updates](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/handshake.md#L490-L563)
to each ordered triple of name, version and platform. A repeated triple
has no effect. Check both positional rules against the greeting. The
[C concatenation helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-scanner.c#L504-L535)
can skip an empty version. The [duplicate check](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-scanner.c#L711-L731)
can combine matches from different triples. Keep the required empty
position and distinct pairing in the contract. Separate direct client
programs check both C helper predictions and late setter acceptance
on an existing socket. Truncation priority,
environment-dependent metadata and pooled clients remain open.

## Stable API selection

Apply the [driver's declaration rule](https://specifications.readthedocs.io/en/latest/versioned-api/versioned-api/)
to every monitored command in each prediction that specifies command
events. This includes a second prediction evaluated after a primary
mismatch. Check all three omitted fields when there is no declaration.
Preserve an explicit false flag. Each predicate keeps its own event
sequence, including a shorter sequence when cleanup is disputed.
Predicates concerned only with replies gain no event evidence.
Redacted commands without observable fields retain the redaction rule.

[API version 1](mongo80/stable.py) is independent of server version 8.0.
Resolve command membership by role using the
[Stable API changelog](https://www.mongodb.com/docs/v8.0/reference/stable-api-changelog/).
The entry for `db.collection.bulkWrite()` is a method. It does not add
a command to the declaration set. Independently, the
[8.0.38 bulkWrite declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/bulk_write.idl#L308-L377)
assigns v1 to the command. In strict v1 the tested stable operations
are accepted both inline and as document sequences. An explicitly false
`bypassEmptyTsReplacement` still supplies an unstable field and requires
APIStrictError before any item executes. Check all counts, item outcomes
and both namespaces. The command table alone cannot certify every command
option. Explicitly excluded stages fail under strict mode.

The [command checks](mongo80/api_continuations.py) require a successful
strict request for each listed command and the additional release
declaration. A membership exclusion requires a canonical command name,
version `"1"`, strict mode and APIStrictError (323). Check write concern
admission with a separate request in the same state. Check its omission
on the original request. See `strictAPI` under `coverage --command NAME`
for the source and the exact example in each available category.

#### Strict API field boundaries

Follow the [release declarations](../../../tests/mongodb/contract/strict_fields.py)
of all 27 commands declaring v1 through shared structures and arrays.
For each of 141 unstable paths identify the first unstable field on
the path. There are 90 such fields. The other 51 require an already
unstable parent. A rejection at that parent supplies no independent
evidence about a child.

The [read cases](mongo80/api_read_fields.py) check 38 fields across
`find`, `aggregate`, `count`, `listIndexes` and `listCollections`.
Add exactly one field to a strict v1 request. Require code 323 and
`APIStrictError`, including for explicit false, empty documents and
an empty external source list. The last case supplies no URL or input.
The count option `fields` is also explicitly ignored for backward
compatibility. Score successful omission with the correct count as a
separate interpretation. Issue the strict request with that field
removed and require success, then read the original row.

For each [C program](mongo80/api_strict_fields.py) declare the version
and strict flag on the client. Omit them in the supplied application
document. Check both options and the absence of the deprecation flag
in the started event, then the C result, reply and matching server
error on rejection. Keep raw and C data in separate namespaces.

#### Strict API write fields

On 22 [write paths](mongo80/api_write_fields.py), require a command
error with code 323 and name `APIStrictError` before any operation.
Read back the single initial row. Remove only the excluded field and
repeat the same strict write. Check the reply including the preimage
or per-item bulk results where applicable. Read the final collection
in identifier order. The counter changes by one on successful update,
which distinguishes duplicate execution.

Use the ordinary inline form for the raw and C paths. Repeat all 18
eligible raw cases with the named OP_MSG sequences and preserve that
encoding for the successful control. In the two-sequence bulk command
the excluded sort is on the second operation. The first operation
would insert a different identifier. No partial insertion is allowed.
For an excluded `userRoles` nested in `runtimeConstants`, preserve
the wall and cluster times in the successful control.

#### Strict API catalog fields

For each of 24 [catalog options](mongo80/api_catalog_fields.py), send
a strict v1 command with one unstable field and require
`APIStrictError` 323. This includes explicit false values. Inspect
`listCollections` or `listIndexes` immediately after the rejection.
Remove that field, keep the same strict mode and repeat the command.
The second catalog read must show the successful change.

For example, a rejected `collMod.index.unique` with `hidden: true`
must leave the index visible and nonunique. Without `unique`, the
index must become hidden and remain nonunique. A time series interval
trial must leave the granularity at seconds. Without the excluded
interval the change to minutes must increase the maximum span from
3,600 to 86,400 seconds. Check data survival whenever the seeded
collection remains.

#### Strict API encrypted fields

The 8.0.38 create declaration marks `encryptedFields` stable. Its
required `fields` array and all three optional state names are
unstable. [These trials](mongo80/api_encrypted_fields.py) specify
the following distinctions in strict version one.

* Supply just the empty array to exclude every array element from
  the stability check. Require 323. Repeat with an equality schema.
* Order one optional name before the required array. The 323
  requirement applies to the whole request. A passing result alone
  cannot distinguish rejection of the name from rejection of the array.
* Omit the array. Require 40414 and `IDLFailedToParse`, including
  an empty schema. With a single optional name, independently test
  whether the server checks its stability first and returns 323.

Inspect the whole database before and after each trial. Require an
empty catalog. Drop only the entire `encryptedFields` option from
the command and issue it again with strict version one. Require
exactly one ordinary collection with empty options. These commands
use no keys and do not perform encryption. The old cache name is
also subject to the separate 8.0 removal check outside strict mode.

#### Strict API cursor fields

With strict version one, [open a cursor](mongo80/api_cursor_fields.py)
on three documents sorted by identifier. Require one result and bind
a nonzero BSON int64 cursor ID. Keep exactly the same API settings on
both `getMore` calls. First supply `term` or `lastKnownCommittedOpTime`
and require 323. Remove just that field. The original cursor must
still deliver both remaining rows in order and close with an int64
zero. Require the original namespace in both cursor replies. A separate
sorted find must still return all three rows.

The replication metadata here consists of fixed BSON inputs for a
strict rejection on a standalone. The separate replica set trials
with observed terms and committed times check actual await behavior.

There are two different questions about a continuation. The
[API parameter test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/api/api_params_getmore.js#L37-L58)
expects success with identical settings. Its example has no replication
metadata. The field declarations mark each tested metadata field
unstable. Keep the 323 prediction above and independently test what
would happen if matched settings admitted these requests. The first
call must deliver the exact remaining rows and close the cursor.
The second must return `CursorNotFound` under the exhaustion rule below.
Neither comparison grants a pass to the field exclusion requirement.

Compare each C event with its own API settings, namespace and metadata.
The original requirement also checks identity with the cursor from
the opening find. The independent verdict on a single call has no access
to the find result. It checks a nonzero BSON int64 in the event and
does not prove identity across calls.

#### Matched cursor settings and exhaustion

The [continuation controls](mongo80/api_cursor_controls.py) keep the
opening API settings for every subsequent command. Use an unversioned
client, version one with strictness omitted, and version one with
strictness explicitly false. In each configuration compare ordinary
continuation with a single term or committed optime. The expectation
that the metadata leaves an ordinary sorted result unchanged is an
inference from the release declarations and the absence of replication
or await behavior on this standalone. Under strict version one use
an ordinary continuation as the control.

Retrieve the first of three rows. A one-row continuation must return
the second row and retain the same ID. A larger continuation must
return the entire remaining suffix and close the cursor. In either
case, [repeat the request after closure](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/find/find_getmore_cmd.js#L29-L39)
using the original ID. Require `CursorNotFound` 43 and no cursor.
Finish with an independent sorted read of all three rows.

#### Stable read and listing options

Under strict version one, [compare 42 read fields](mongo80/api_stable_reads.py)
one at a time. The control can omit an optional field. For a required
pipeline or cursor, replace an empty value with a populated one. Keep
database filters restricted to names reserved for the trial. Check
both raw replies and the C started commands and results.

* The four source rows have identifiers 1 through 4 and tags
  `k`, `K`, `b` and `a`. Equality with `k` returns one row under simple
  comparison and two under English collation with strength two.
  Preserve multiplicity without imposing an order on unsorted reads.
* Apply a variable lower bound of 2, sort by identifier, skip one row,
  take two and project out the tag. Both find and aggregate must
  return exactly identifiers 3 and 4 in order.
* Use an output pipeline for explicit write concern and the validation
  flag. Inspect all output rows, remove them and confirm the collection
  is empty before repeating the pipeline. Check the source again.
* For listings, distinguish detailed and name-only results. Check
  exact names under an explicit authorization flag, verify the
  identity index and relate database size totals to the listed entry.

Explicit false or an unused variable tests admission. It does not
exercise every effect of an option. Exchange requires a separate
protocol. Stable children of excluded runtime constants still have
an unstable parent.

#### Stable write options

The [strict write programs](mongo80/api_stable_writes.py) cover 81
stable field declarations in five commands. The update and delete
variants of bulk writes each declare `filter`, `multi`, `hint` and
`collation`. Test each operation separately. The four stable children
of `delete.runtimeConstants` have an unstable parent and are outside
this success set.

Seed and inspect two rows in each namespace. Issue one operation,
check its counts and any returned image, then read the entire
collection in identifier order. In particular, a suppressed successful
bulk result still requires the corresponding count and changed row.
Use each statement number form separately. Pipeline constants feed
a computed field, array filters select the element to change, and
command variables select the row. Explicit false flags and empty
legacy scopes are admission checks.

Repeat inline commands through a configured strict C client. In
addition, use the named OP_MSG sequences for the four batched
commands. Require `ops` and `nsInfo` together for bulk writes.

#### Stable catalog options

The [strict catalog programs](mongo80/api_stable_catalog.py) keep
version one strict throughout each state change and inspection.

* Start with a nonnegative score requirement. Compare strict and
  moderate schema validation, each with error and warning actions.
  Insert a negative score, using an explicit bypass if the insert
  was rejected. Only strict validation with error action rejects
  the update that leaves that score negative. Tighten the threshold
  to 20 under strict validation and error action. Check the stored
  policy, the rejected change, the successful repair and all final
  scores. A failed item in a successful command remains an item
  error through the C simple command API.
* Create a filtered view, change only the pipeline and then only the
  underlying source. Inspect the definition and the single matching
  row at each stage. Read back both original collections.
* Check the identity index on an uncapped collection. In separate
  English collation cases, omit the unstable version field from
  the request. Require it in the complete effective collation in
  the catalog and on the identity and secondary indexes.

#### Stable index changes

Build two ordinary indexes on an existing collection in strict
version one. [Check the full catalog](mongo80/api_stable_indexes.py)
before and after every change. Use the top-level version field and
check both resulting definitions. On a single voting member use
`majority`, `votingMembers`, one and zero as separate commit quorum
values. If a reply includes the optional quorum, require the requested
value. A direct C command must carry the direct connection's expected
read preference in its event.

Alternate the name and key selectors on the same index. Hide it,
repeat the change, unhide it, enable TTL and change the interval.
Check absence of old and new visibility fields on the repeated hide
and absence of an old duration on conversion. The stored score is
numeric and cannot expire as a date. In separate histories drop an
index by name or by key, or drop both by array or wildcard. Require
the exact surviving indexes and original document in each history.

#### Stable storage options

Use [separate strict v1 histories](mongo80/api_stable_storage.py)
for time series with matched custom rounding and span, and for widening
granularity from seconds through minutes to hours. Inspect the public
and backing catalogs after creation and each change. After disabling
expiration, allow an omitted public value or the literal `off`. Require
absence on the bucket collection, as in the release test. Insert two
measurements with the same public identifier and require both in time
order after the changes.

Check an explicit named v2 clustered index on date identifiers with
and without collection expiration. Require agreement between the two
catalog listings and a sorted read. The stored dates in these trials
are in the future. The contract makes no demand on when a background
worker deletes expired data.

Creating a capped collection requires the excluded size field.
Send that preparation command without API parameters. In the same
history send strict parameters on every subsequent command, including
the C command bodies and their events. Double the byte capacity, then
increase the count limit from two to three. Check both dimensions at
each point and require the final three of five sequential writes.

#### Stable plans and cursor disposal

Under [strict version one](mongo80/api_stable_cursor.py), explain
a find with two matches and a find with none. Use all three verbosity
values and an omitted setting. Keep the API declaration on the outer
command. Read the same ranges separately and compare them to the
selected rows. Reuse the release plan predicates, including
alternatives for competition between plans. The Stable API does
not promise a particular plan representation.

Open one cursor or two live cursors before asking to close any. The
empty list leaves them live. Close the first, then in the two-cursor
case send that retired handle alongside the other live handle. Check
the complete partition into killed, missing, alive and unknown.
Repeat closure for each retired handle, require cursor-not-found on
continuation, and read all stored documents. Check the same actions
and replies through a configured C client.

#### Stable change streams and continuation limits

On one voting member [start a strict watch](mongo80/api_stable_stream.py)
after a majority write. Open at collection scope and at database scope.
At database scope use the returned cursor namespace to select the
continuation and disposal collection. First request expanded events,
require code 323, then omit the option. Check the initial resume token
and two empty batches with different wait limits on the same handle.
Each batch must retain a token and leave the cursor open. Close it
and require the original rows. No elapsed-time bound is inferred.

For a sorted non-tailable cursor, send a time limit only in the trial
continuation. The release test requires a command error with no exact
code assigned. Bind a positive code on the C reply and require that
code on the same call's server error. The control must exhaust the two
remaining rows. In either case read the original data again.

#### Stable hello requests

[Send strict greetings](mongo80/api_stable_hello.py) with an empty
compression list, shell flags, host information, a mechanism query for
an absent account, the ordinary load-balancing flag, or a topology
version paired with its wait parameter. Repeat without the option.
Require the same connection on the wire. In both modes require a
writable primary, wire version 25 and a typed topology version.

Only the fresh wire connection can supply initial metadata or the
internal wire range here. On the metadata connection require code
186 for a second document, then check that a plain greeting and
one carrying the C monitoring example's speculative marker succeed.
This marker supplies no credentials and makes no authentication claim.
Inspect the original application name and connection using unversioned
diagnostic reads. The configured C path covers the eight ordinary
option groups on a connection already initialized by the driver.

The monitored C sequence begins with a visible strict greeting.
A second metadata document must return code 186 to the callback
and the caller. Between two plain greetings send the speculative
marker from the monitoring example. Require empty started and
succeeded bodies for that command and a successful outer reply
to the caller. Correlate the server and connection across all five
commands. The redacted event supplies no field-level evidence.

For the two ordinary greetings surrounding the marker, require
both application events to omit initial metadata, the internal
wire range and speculative authentication. The
[stable field audit](../../../tests/mongodb/contract/stable_visibility.py)
accounts for every declaration with a planned wire success and
no corresponding visible C success. It checks the redacted login
and marker, repeated metadata, ordinary greeting, external exchange
and driver-managed parent session. Report both step verdicts for
each pair. A failed planned C success stays in the acceptance table.

#### Stable exchange declarations

The aggregate IDL at lines 304–308 labels `exchange` stable and
identifies its internal use. The reply comment at lines 220–224
calls the option unstable. [Check both readings](mongo80/api_stable_exchange.py)
on a private producer connection. Use a single consumer so every
expected record is in the first batch, even at the uppermost BSON
key. Test the explicit field declaration as the primary obligation
and look independently for strict error 323. Repeat the same producer
request without version parameters on the same connection.

An ordinary application cannot claim that internal capability. Reuse
the release test's broadcast request with majority concern and also
omit the concern. Allow its two published rejection codes, 2 and 323.
Require the same code on the C call and the reply. Remove only the
exchange field, check the projected records and re-read the source.
The acceptance table identifies the eight internal declarations.

Repeat the producer's two key range requests over ordinary wire
and C connections. Keep the projection to MaxKey, one consumer,
both endpoint sentinels, the batch size and empty concerns. Apply
the release rejection set to each complete producer request.
Then remove only `exchange`, require all six projected values in
one cursor and confirm the six original source documents. Keep
the external rejections separate from internal field acceptance.

The [release test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/api_version_stage_allowance_checks.js#L92-L103)
accepts both error codes. Its explanation predicts that BadValue
precedes the API restriction. Independently check code 2 alone
for the broadcast and key range cases, including the C error.

#### Stable session selectors

In [each owner history](mongo80/api_stable_session.py), use an
unversioned startSession to bind the private parent UUID. Set strict
version one explicitly on subsequent commands. Test the parent
identifier alone and with its anonymous owner digest. A child UUID
can be refreshed with or without its retryable parent transaction
number. A number alone requires error 72. End each child form and
require the same error, then refresh and end the parent.

Keep the data visible before and after the management commands.
On the wire attach the parent to writes and intermediate reads.
The C driver uses its own implicit application session. Require
the selected owner in each explicit management argument on both
paths. The final read omits that owner. No check requires synchronous
eviction of the session record.

#### Strict transaction recovery

On [a private single-shard router](mongo80/api_stable_txn.py)
create a collection and write inside a transaction. Repeat using a
parent session, a child UUID, and a child UUID with a retryable parent
number. Keep the outer transaction number distinct from the parent
number. The write must identify the recovery shard. Forward that
token on completion. The outside read must see the write only after
commit. The session setup is unversioned.

For the C transaction helper, configure strict version one before
any session action. Insert and read, saving the recovery document
after each. Require the second document on the terminal event and
the same server through the body and completion. Each start must
pair with a success by request ID and server. This matters for
abort because a local success alone cannot establish the wire
outcome. Require the final read to show the correct committed state.
These two C histories treat the token as opaque.

Six additional histories set local, majority or snapshot read
concern on the transaction. The initial insert must include the
level. Neither the subsequent read nor the terminal command may
include it. On this single-shard deployment the write chooses
the [recovery shard](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/txn_recover_decision_using_recovery_router.js#L112-L121).
Require the specific document with `recoveryShardId` equal to
`config` on each body success and on the terminal command.
The C driver still forwards the entire document unchanged.
Check the application or admin database in each event and require
nondecreasing cluster times with a binary signature hash and int64
key identifier. These assertions check the times the driver sent.
They cannot establish that every newer response time was forwarded.

#### Stable fields with restricted use

A stable declaration alone cannot confer permission or supply a
missing precondition. [Check both Boolean values](mongo80/api_stable_restrictions.py)
of the internal temporary collection option from ordinary clients.
Each attempt must fail, leave a fresh database empty, and allow the
same create command after omission. Require an ordinary collection
with empty options and its identity index.

Use an unprepared transaction with matched strict settings. Check
that the write is private before commit. A positive BSON timestamp
and a zero timestamp both require code 72. An integer requires 14.
Allow abort to succeed or report an absent transaction after failure.
Require the final committed view to remain empty. A separate omission
control commits normally and exposes the row. The prepared controls
are in the separate `prepared` suite. Their preparation command
provides no strict v1 acceptance credit.

#### Monitored standalone administration

Use `--suite monitored-admin` for [C database commands](mongo80/monitored_admin.py)
against a private standalone. Require the started event and its reply.
Check strict v1 rejection of `getLog`, `setParameter`, `shardingState`
and `top` with code 323 in both error channels. Each later request
is independent of the preceding rejection. Run unversioned commands
in separate C clients.

Check the initial log level, raise it to two, read it back and restore
zero. Check the available log names before and after reading both logs,
including a rejected obsolete selector. Track the two cumulative counts
separately. Require disabled sharding. For `top`, use two fresh namespaces
and verify exact event and lock count increments on the active namespace.
The other namespace stays idle until a final read exchanges their roles.

#### Administrative calls on the active primary

With `--suite monitored-replica`, use the original one-voter
configuration as the [second initialization request](mongo80/monitored_replica.py)
after a confirmed majority write. Require [AlreadyInitialized](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/db/repl/replication_coordinator_impl_test.cpp#L411-L430)
(23). Also reject an idle primary catch-up abort, enabling or
disabling secondary maintenance on the primary and a request
to replicate from itself. On the C path require the same server
code in the command reply and driver error for each request.

After every rejection, verify the original committed configuration,
healthy sole primary with no upstream, writable greeting and another
majority insert. Check all six documents in order. Keep each wire
and C sequence in an isolated replica set.

#### Audit command availability in Community

Use `--suite audit` for the [Community catalog checks](mongo80/audit.py).
On the wire and independently on a C client require an empty modules
array in `buildInfo` and the absence of all three audit commands in
`listCommands` before and after trying them. Require code 59 with
`CommandNotFound`. Each attempted command needs its own started event,
failed C result and matching server error. An authorization failure
does not satisfy this check. This supplies no evidence of an active
Enterprise destination, configuration change or logged message.

#### Monitored router admission

Use `--suite monitored-router` for two [C histories](mongo80/monitored_router.py)
on a private config shard. Leave every namespace quiescent. On the
ordinary client use the application database for collection decisions
and config transitions, an absent name for shard removal, and the
router for the member-only cleanup. Require a command error and
the corresponding C error on each call. Verify the original shard
listing and the two stored rows after every rejection.

Use a second client configured for strict version one. Verify the
seven router commands on admin with code 323 and `APIStrictError`.
Check the started API fields, both error channels and a successful
ordered read after each refusal. The client supplies the version.
The input command contains no version options. The raw overlapping
operation histories separately exercise active migrations.

#### Cancelling a private operation

Use `--suite interrupt` for the [wire schedule](mongo80/interrupt.py)
and its [C counterpart](mongo80/monitored_interrupt.py). Keep the
writer on its own connection. On the control client, acquire the lock
before starting the insert. Retry only a complete empty active-operation
result with the lock still held, for at most ten seconds. Require one
active entry matching the tag, namespace and insert, a refusal outside
admin, and a second view with the same operation number before sending
the admin cancellation. Both clients must emit the specified events.

The blocked call completes after the admin command. Require interruption
11601 from the command or the sole write in its reply. Confirm removal
from the active view, unlock, read only the original row and check the
original and a fresh row after a subsequent insert. A literal operation
number or reordered schedule fails validation before either client opens.

#### Explicit certificate authentication from C

Use `--suite x509` on a private TLS deployment. Each
[application command history](mongo80/certificate_users.py)
starts on a fresh connection with the generated client leaf. Check
anonymous status before calling `authenticate` on `$external`, once
with the registered subject and once by inference on another client.
Require the started command name, database and an exactly empty
command document. The caller still receives the subject and database
in the command result. Check the read role, two empty reads around
a refused write, logout, anonymous status and a refused read. Both
refusals must return code 13 to the caller and in the BSON reply.
The separate URI and pool controls cover automatic authentication.

#### Computed remainders in a find

Use `--suite find-remainders` for the [projection cases](mongo80/find_remainders.py).
The release test supplies thirteen numeric pairs. Project their
remainders in key order and require the wider BSON type, including
when a double divisor is integral. Apply nonfinite values as the
first or second operand and require the projected key set on every
row. Read all stored inputs after each group.

For zero divisors, use the three matched input types in the published
`find` test. Require code 16610 or its listed slot-based alternative
4848403. On each C call require its started event and equality between
the actual BSON and C error codes. These checks make no prediction
about a separate decimal error code.

#### Expressions across find cursor batches

Use `--suite find-computed` to check [computed fields](mongo80/find_computed.py)
in the manual's inventory and report projections with fixed inputs.
Read two rows per batch. Check status replacement, unit-bearing
area, missing and null aliases, a conditional array count and
formatting of a fixed leap day. Read the stored rows again after
exhausting each cursor.

Bind two integer constants on the command. Use one in the selector
and the projection, and the other in expressions including a nested
`$let`. All fields read the original input. A missing member in an
array becomes null. An expression returning `$$REMOVE` omits the
field. Change both constants for the next cursor. On the C path
check every find and getMore event and all rows in order.

#### Computed images from findAndModify

Use `--suite computed-images` for the [wire and C schedules](mongo80/computed_images.py).
Reject a conflict between an included parent path and a computed
child before changing the row. For updates and replacements, check
the old and new image choices. For deletion, project the removed
row and require a null result on a second attempt. A successful
upsert with no prior image also returns null by default. Distinguish
it by the inserted identifier, count and stored row.

Use a different command variable on every call. Evaluate the final
update pipeline against the source, then the projection against
the updated row with the same binding. Verify the full collection
after each step. The C collection helper must supply the expected
fields and command variables in the monitored operation.

#### Expression operators inside find projections

Use `--suite find-expressions` to exercise 151 expression names
through [computed find fields](mongo80/find_expressions.py). Take the
first positive input for each name from the paired expression tests.
Compile the projection against the input row before dispatch. Check
the selected fields and a second read of the original row. Repeat
with the C collection helper, including its projected command event.

Nest array `$slice` inside `$let` because a direct `$slice` field has
projection syntax. Use a published vector for the computed hashed
key. Keep `$sampleRate` in the match context and `$meta` in the index
metadata cases. The separate `$vectorSearch` spelling in the expression
inventory has rejection cases only. Each projection checks one use of
the operator. Operand restrictions remain in the focused operator tests.

#### Invalid operands in find projections

Run `--suite find-constraints` for the [paired operand checks](mongo80/find_constraints.py).
The same expression restrictions that apply to an aggregation
projection also apply inside the ordinary find projection. Use
each source input on its own collection. Issue the valid projection,
then change only the projection and require a command failure.
Check the same operator in both requests and preserve any published
error number or finite set. For the C database API check the
started event and match the C error to the specific BSON reply.

Repeat the read without a projection. The pair earns credit only
when setup, control, rejection and readback pass on both paths.
Sibling-field tests exercise document grammar. The array slice
expression stays inside a lexical expression in both variants.
The independent aggregation controls retain their own scores.

#### Expression operators on modification images

Run `--suite image-expressions` for the same 151 expressions in
[`findAndModify.fields`](mongo80/image_expressions.py). For each input
project the original row, set a marker to 1, change it to 2 and request
the updated image, then remove the row and request its final image.
The original projection must omit the marker and the next two must
report 2. Check a separate unprojected read after each operation for
the stored marker sequence of 1, 2 and no row. Repeat with the C
collection helper and require the corresponding command events.

#### Array projections on modification images

The [array cases](mongo80/array_images.py) run under `--suite array-images`.
A query on a scalar array, a dotted path or an element condition
selects the position for the original and removal images. Require
the singleton at that position. The 8.0.38 test for SERVER-6865
rejects the same positional projection with `new: true` without
specifying an error code. Require a command error, match the driver
code and verify storage before proceeding. A projection using
`$elemMatch` can inspect the updated array. Pop the first element
twice. Check the new first match and then omission of the empty
array in the image, while the stored row retains the empty array.

#### Text metadata on modification images

Use `--suite text-images` for the [two named searches](mongo80/text_images.py)
in the 8.0.38 nonretryable fixture. Build the default text index on
the four published inputs. The single-term search for `four` selects
document 4 with a score of 1.1. For `one two`, three documents
match and a text score sort selects document 3 with a score of 1.5.
Require those exact scores only on requests that project them.
Check the original and updated values, the removal image and all
rows after each change. Require the C command event for every
modification. The profile excludes other text and index inputs,
changes to the indexed field, retryable writes and sharded execution.

#### Index key metadata

Use `--suite index-metadata` for the
[unsharded debugging cases](mongo80/index_metadata.py). Exercise
inclusion, exclusion, both identifier flags, metadata alone and a
sorted projection. The compound index hint must return the key in
the order `a`, `b`. With only the primary index present, the scan
omits the metadata field entirely. The C event must retain the
index key order during creation and hinting.

For metadata alone, `find` keeps all original fields and aggregation
keeps the identifier. With identifier exclusion, `find` keeps both
ordinary fields and aggregation keeps neither. Check the explicit
8.0.38 expected documents for each command. Other plans, releases
and index representations can change this debugging output.

#### Comparisons inside projected images

Run `--suite image-collation` to reuse the
[terminal projection inputs](mongo80/collated_projections.py)
for [reads and modifications](mongo80/image_collation.py).
The effective comparison comes from an explicit command option or
the collection default. Select the first row in identifier order
for each update. Compare its projected values against a full
projected read, then distinguish the original and updated images
with a stored marker. Require the original spelling of every value.

The cases cover case folding, accents, numeric strings, nested
expressions, set membership and literal text operations. Explicit
simple collation reverts to binary comparison. Only the declared
string and comparison domains have predictions.

#### Collated array projections

The [array collation cases](mongo80/array_collation.py) run under
`--suite array-collation`. Compare words with English secondary
strength on the command, overriding a case-sensitive collection
default, or inherited from the collection. Require the original
spelling at the matched position in the read, original update image
and deleted image. Skip scalar array entries when matching a field
of an embedded document.

For the four published elements, `$sortArray` must put both spellings
of A before both spellings of B. The 8.0 manual leaves stability
unspecified. Permit precisely the four orders within those groups.
Missing array inputs produce null. Check every stored row after
each change and keep the original array order in storage.

#### Computed update pipelines

Run `--suite pipeline-expressions` to check each of the 151 ordinary
expressions in a [two-stage update](mongo80/pipeline_expressions.py).
Start with a scalar on one row, a document with a sibling on another
and a third row outside the filter. Set a nested value and save its
old parent in the same stage. Require the original parent on each row
and preserve the sibling. The next stage copies the updated parent.

Check both selected documents, the unchanged third row and two
modifications. Bind each computed document only after its full
expression predicate passes. Compare its copy with that binding.
Repeat only the copy for the first row. Require one match, no
modification and an identical final read. An unordered set result
must keep its stored order on copying. A random value must remain
the same across both reads. Repeat with the C collection helpers.

#### Expression predicates on reads and writes

Run `--suite selector-expressions` for [151 predicates](mongo80/selector_expressions.py)
on both the wire and the C collection API. For each expression, compute
the reference operands in the formal model before issuing any command.
Rows 1 and 3 must match and row 2 must fail. Recompute the operand
for each id, including conversions of `$_id`. For distinct integer
arrays require set equality and equal cardinality. For a random
double evaluate one draw under `$let` and use disjoint bounds.

Read both selections with `$expr`, update every positive match and
read all three rows. Delete the complement with the same negation
used on the read. Check the counts and every surviving field. A
different pair of survivors fails even when the counts agree.

#### A failing expression in the second update stage

Run `--suite pipeline-constraints` to check [429 operand
restrictions](mongo80/pipeline_constraints.py) across the 151 ordinary
expressions. Each test inserts one document with a zero counter. A
valid two-stage update increments it and computes a value. Change only
the assignment in the second stage, keeping the same query and counter
increment. Require success at the command level, one error at item
zero, zero matches and zero modifications. Preserve the expression's
published code constraints where available.

Check every field, including the previous computed value and the
counter of one. The read uses no data from the second reply. Its
verdict can therefore distinguish an unexpected acceptance with a
visible change from a different error code. The raw C database
helper must expose the item error in its BSON reply. Credit for the
rejection requires the control and readback on both paths.

#### Independent date parsing predictions

Run `--suite date-constraints` to examine the [three disputed
operands](mongo80/date_readings.py) across aggregation, find and
pipeline updates. The original interpretation rejects a timezone
argument on a string ending in `Z` and requires four digits for
`%Y`. Score a second interpretation using the existing calendar
controls. Restrict it to the two explicit UTC forms and the complete
date with year 201. Compute the UTC instant independently of the
server and require the complete control command to predict that
same date.

The second reading requires that exact timestamp in either
projection. An equivalent date in the update must leave the same
stored date and increment the counter again. Compare the write
counts and all stored fields separately. Both C predictions require
the same monitored events. A successful second reading gives no
credit for a required rejection. Nonzero offsets, regional names
and incomplete dates do not receive this alternative.

#### Sunday week layouts on collection cursors

Run `--suite date-input` for the [Sunday input cases](mongo80/date_input_cases.py).
The table reading predicts the four complete dates and a conversion
fallback on an incomplete date with either trailing `%U` or `%w`.
The separate syntax interpretation requires 18536 even before the
fallback. In the C collection cursor case require a matching event,
no rows, a server error and the same code in the
[cursor error document](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/doc/mongoc_cursor_error_document.rst#L23-L47).
Read every source row after either outcome. The incomplete date with
neither directive is a positive control for the fallback.

#### Stable shared arguments

Use [explicit strict requests](mongo80/api_stable_shared.py) with each
deprecation setting, a positive insert time limit, a document comment
and a UUID operation key. Test four read preferences on the private
standalone and repeat the query without the preference or key.
The C client must carry the options in its monitored events.

On a replica member and through a router, propagate the signed cluster
time from an acknowledged majority write to a majority read after its
operation time. Require nondecreasing clock values and the original
rows. On each deployment issue an upserting increment twice with
the same session, transaction number and statement identifier.
Require the original upsert result twice. Only the second execution
reports the retried statement. Check the stored value for exactly
one increment.

Supply local, majority or snapshot read concern on the first
transactional insert. Omit it on continuation. Require private
visibility before commit, a majority commit and public visibility
afterward. Use statement IDs 0, 1 and 2 on the transactional insert,
read and commit. The read and commit use the shared declaration.
The insert and the separate retry test have command-local declarations.

On the strict C router suite, repeat each explicit read level and
each outcome using `stmtId: 1` on the transactional `find`. The
[C cursor API](https://mongoc.org/libmongoc/2.6.1/mongoc_collection_find_with_opts.html)
forwards extra options and the [generic declaration](https://github.com/mongodb/mongo/blob/r8.0.38/src/mongo/idl/generic_argument.idl#L121-L125)
accepts an optional signed int32. Require that exact tag and value in
the started command and require omission in its control. Keep the
succeeded event, recovery token, transaction identity, selected server
and final visible state checks. A read establishes forwarding and
acceptance only. Retry receipts require the separate repeated writes.

#### API continuation parameters

Let P be either the empty set of API parameters or version `"1"` with
each of the two flags independently absent, false or true. There are
ten such parameter maps. Save P at cursor creation or the first
transaction statement. For every ordered pair (P, Q), require equality
of both the key sets and the corresponding values for continuation.
Otherwise require APIMismatchError (347).

* The [cursor tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/api/api_params_getmore.js#L21-L60)
  use `find` followed by `getMore`. On mismatch, send `killCursors` with
  P. The exact handle must be killed or already missing, with no live
  or unknown handles in the reply.
* The [transaction tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/txns/api_params_transaction.js#L26-L103)
  use Q for a second insert and for commit or abort. Check the two
  replies independently. On mismatch, clean up using P. The published
  test leaves the cleanup result unspecified. This profile admits
  success or an already absent transaction (251). Require a separate
  read outside the transaction. Only a matching commit publishes both
  inserts. Every other path leaves just the original row.

The [public error table](https://www.mongodb.com/docs/v8.0/reference/stable-api/)
specifies InvalidOptions (72) for a true strict or deprecation flag
without a version. The [8.0.38 parameter tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/api/api_version_parameters.js#L14-L50)
require 4886600 for a flag supplied without a version, including explicit
false. Enforce the release code and check the public condition
independently whenever it applies. Neither error permits a partial write.
A numeric API version or string flags with version `"1"` require
TypeMismatch. Check all [17 find and aggregate options](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/api/api_version_unstable_fields.js#L16-L65)
one at a time under strict v1. Supplying an unstable field requires
APIStrictError even if its value is false or an empty document.

The [versioned C client](mongo80/stable_client.py) accepts one declaration
before its first application call. A second setter call fails locally.
The [driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/versioned-api/versioned-api.md#L97-L130)
requires explicit false flags to be transmitted and absent options to stay
absent on application commands, including every continuation. Command
monitoring does not expose the initial handshake. The
[compression checks](mongo80/client_compression.py) inspect the
negotiated connection. A [private peer](mongo80/api_peer.py) also
checks the first request with each of six client configurations.
For a declaration, require an uncompressed OP_MSG hello on admin.
The initial message must carry every explicit API option. With no
declaration, this single-threaded release starts with an OP_QUERY
legacy handshake and no API options. The peer uses the planned
response format and checks the next OP_MSG on that connection.

The [published programs](mongo80/api_programs.py) use a fresh client
for each declaration. The [source audit](../../../tests/mongodb/contract/published_api.py)
checks all 47 command-start events in the [strict](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/versioned_api/crud-api-version-1-strict.json)
and [deprecation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/versioned_api/crud-api-version-1.json)
cases. The [input vectors](inventory/api_programs.jsonl) retain
arguments, owner and initial records. The model computes each event,
the caller's result and a sorted readback. An ordered collection
batch emits six separate commands. A find with batch size three and
five matches emits a find and one continuation. Every event must
include exactly the configured versioning fields.

Under strict v1, `distinct` and the excluded `$listLocalSessions`
stage fail with code 323 and name `APIStrictError`. Require the
published message fragment for the distinct read, and a cursor
error without rows for the aggregate. With deprecation checking
alone the read returns an unordered set of distinct values, and
the pipeline yields one cached session. The latter check uses the
isolated session store schedule. Session identity is unspecified.

The [transaction inputs](inventory/api_transactions.jsonl) add
the two [terminal actions](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/versioned_api/transaction-handling.json).
Bind the explicit session before the first statement. Send the
same API version, session and transaction number on two inserts
and the terminal operation. Only the first statement starts the
transaction. With no custom concern, allow the inherited server
default on completion, either omitted or an empty document.
Read after releasing the session. Both extra rows are present
after commit and absent after abort.

The [database command helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_database_command_simple.rst)
has six ping histories on a deployment. Four further
[guarded examples](https://github.com/mongodb/mongo-c-driver/tree/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/versioned_api)
run only on a peer. An undeclared client must forward caller-supplied
API options even if invalid. Combining manual options and a declared
API is outside the [defined helper behavior](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/versioned-api/versioned-api.md#L138-L143).
The peer sends a scripted error. Require its code, message, server
domain and reply document at the C boundary. The injected errors
do not adjudicate server behavior or the open missing-version
question. The two test-only commands and API v2 remain private
inputs without a server command claim.

For a disputed documentary obligation S, split the judgment into P and S.
Require the ordinary predicate P before evaluating S. Retain the exact
documented requirement in S. It must be ground and separately registered.
Neither its result nor any information from the observed response can
affect another step. Any pending S precludes a clean verdict.

### Metadata validation

Each [metadata history](mongo80/metadata.py) with a server-wide selector
runs in a private catalog. A missing database or collection name leaves
that dimension unrestricted. When both are present use their intersection.
For the selected V1 profile, strict validation reports a finding per
text index. Require namespace, numeric code, name and a nonempty explanation.
Disabling strict validation suppresses that finding. The command checks
metadata without repairing it. Repeat the scan after dropping a named index.

The [validateDBMetadata field description](https://www.mongodb.com/docs/v8.0/reference/command/validateDBMetadata/)
reverses the command success flag. Its worked example specifies a
successful validation with an incompatible index. The
[runCommand response definition](https://www.mongodb.com/docs/v8.0/reference/method/db.runCommand/#response)
and [C driver's command checker](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-rpc.c#L172-L198)
support the example. Use numeric one for command success. Evaluate
`apiVersionErrors` independently of that flag.

For the [response size limit](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/validate_db_metadata_limits.js#L1-L23),
build a sparse index in each of a hundred new collections split evenly
across two databases. Each index name is 200,000 ASCII bytes long.
Their names alone exceed 16 MiB. A global strict scan must set
`hasMoreErrors` to true. Accept any nonempty proper subset of the
affected namespaces, each at most once. Require APIStrictError and
the index name in each finding. Scanning each database separately
must return every finding in that database exactly once, with the
flag absent or false. A subsequent non-strict scan must be clean.

The [8.0 index restrictions](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#stable-api)
give three distinct tests. Strict clients cannot build a text index.
A hint requiring an existing sparse index fails in strict mode and
works in the ordinary profile. The [sparse field declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/create_indexes.idl#L111-L114)
identifies the field as unstable. Preserve the strict creation rejection
and unchanged catalog requirements independently of the consistency
check. After an ordinary sparse build, require a strict metadata finding,
no non-strict finding, and a clean strict report after the index is dropped.

For two consecutive observations x and y, the consistency condition is
`(reject(x) ∧ unchanged(y)) ∨ (build(x) ∧ published(y))`. Both pairs
are computed from the original catalog before any connection. Each
observation must satisfy exactly one predicate. Check that their
positions agree. No branch changes a request, binds a server value
or consults the separate comparison result.

## Reading a standalone collection

The [read histories](mongo80/find_cases.py) place explicit bounds on a
dense ascending integer index. A key `k` is in the scan when each supplied
bound holds, `min ≤ k` and `k < max`. Intersect with the filter before
sort and projection. Require the indicated index to exist. When the
secondary key is bounded with no hint or primary-key equality, require a
command error. Check [returnKey](https://www.mongodb.com/docs/v8.0/reference/method/cursor.returnKey/)
on a forced index and a forced collection scan. In the latter case keep
one empty document for each match. For a fixed collection, bind a fresh
opaque int64 for each [record identity](https://www.mongodb.com/docs/v8.0/reference/method/cursor.showRecordId/)
and reuse it by document identity on subsequent reads. Do not constrain
the allocation order, storage format or values after writes.

Bind integer `let` constants once per find. Evaluate `$expr` in that
scope before splitting the resulting rows into batches. Small sorts
exercise either disk-use setting and an unbounded timeout. Published C
examples separately constrain explicit and omitted `allowDiskUse` in the
started event. The command-only examples make no assertion about rows.
Compound and descending bounds, multikey indexes, spilling, deadlines and
parallel writes are outside these histories.

For a quiescent, unsharded collection the [available read level](https://www.mongodb.com/docs/v8.0/reference/read-concern-available/)
has the same effect as local. Use the current abstract data for find,
aggregate, count and distinct. A continuation uses the existing suffix.
These cases do not establish rollback, replication or causal guarantees.

For the [C client](mongo80/concerns.py), choose the explicit level,
otherwise the collection's level. Omit the field if neither is set.
Even an explicit local level must appear. The [command assembler](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L873-L898)
skips the field on getMore. A malformed level on find fails locally
before the driver sends an operation.

### Diagnostic option types

The [diagnostic controls](mongo80/diagnostic_option_pairs.py)
cover 27 listed paths on ten commands. For each of the 25
constrained fields predict command failure with a positive code
and a nonempty message for a single generic binary substitution.
The two unrestricted comments have valid requests. Use the same
observations through the simple C command, including its started
event, reply, error domain and the code of each separate failure.

| Commands | Control and state checks |
| --- | --- |
| [collStats](https://www.mongodb.com/docs/v8.0/reference/command/collStats/), [dbStats](https://www.mongodb.com/docs/v8.0/reference/command/dbStats/) | Use a scale of 4.75, with integer part 4, and request free space on the database. Check counts, sizes, allocation relationships, index counts and the sorted data. |
| [dataSize](https://www.mongodb.com/docs/v8.0/reference/command/dataSize/) | Use the primary index and the interval from 1 inclusive to 3 exclusive. The first two of three documents occupy 192 bytes. The estimate uses two times the mean of 128 bytes. |
| [dbHash](https://www.mongodb.com/docs/v8.0/reference/command/dbHash/) | Bind both collection identities and the selected collection and database checksums before the rejection. The typed request selects one existing and one nonexistent name with an explicit time limit. Require the selected collection alone and the same identities and checksums on repetition. |
| [connectionStatus](https://www.mongodb.com/docs/v8.0/reference/command/connectionStatus/) | Toggle the privilege list on a private unauthenticated connection. Check field omission with the switch off. |
| [validate](https://www.mongodb.com/docs/v8.0/reference/command/validate/) | Use clean data with two indexes. Request full, metadata, repair or BSON conformance independently. Use a false background flag for this standalone control. The separate enabled profile retains its availability distinction. Check the original UUID, records and indexes after validation. |
| [validateDBMetadata](https://www.mongodb.com/docs/v8.0/reference/command/validateDBMetadata/) | Create three text indexes across two databases with one repeated collection name. Require one strict error at the exact namespace, two for each wider selection with only the original in common and none when strictness is off. |
| [explain](https://www.mongodb.com/docs/v8.0/reference/command/explain/) | Reject both binary and an unknown verbosity string. Explain a multi-update using execution statistics, then verify none of the candidate modifications persisted. |
| [compact](https://www.mongodb.com/docs/v8.0/reference/command/compact/) | Check the estimate and forbid a freed-byte count on a dry run. Require the same rows and index definitions before and after it. |
| [profile](https://www.mongodb.com/docs/v8.0/reference/command/profile/) | Reject a rate of 1.5 as well as malformed types. Read back the old state before changing it. Require a shared sampling rate and threshold, database-local level and filter, and restored defaults. Keep the separate published note comparison on first filter installation. |

### Cursor and capped collection option types

A [standalone cursor](mongo80/cursor_collection.py) over ten rows
starts with the first two in ascending identifier order. Keep the
identifier, database and session unchanged. Change only the collection
in [getMore](https://www.mongodb.com/docs/v8.0/reference/command/getMore/).
The [published wrong-namespace case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/query/getmore_invalid_namespace.js#L13-L47)
requires error 13 for a different ordinary name. A separate
[empty-name case](https://www.mongodb.com/docs/v8.0/reference/limits/#restriction-on-collection-names)
requires a command error with a positive code. Neither reply may
carry a cursor. Retry with the original collection. Require the
remaining eight rows in order and a zero int64 cursor id. Repeat
both cases with monitored C database commands.

The [input check](mongo80/idl_callbacks.py) distinguishes an empty
or NUL-containing string from a simple name, the two documented
command suffixes for listCollections and bulkWrite, or a suffix
extracted from a bound namespace in the same database. A different
ordinary name satisfies this shape check. Its mismatch with the
open cursor is a separate state constraint.

The [capped controls](mongo80/capped_option_pairs.py) cover the
13 option paths of four commands. Require rejection of generic
binary in place of each of the nine constrained paths. Comments
have positive witnesses. Repeat through the monitored simple
database API, binding each error code to the corresponding C
error and the live cursor identifier to its uses.

* Insert identifiers 4, 1 and 7 in that order. Open a tailable
  cursor with `awaitData`, read two rows and retain its nonzero
  identifier. Reject a malformed collection, batch size or
  timeout on [getMore](https://www.mongodb.com/docs/v8.0/reference/command/getMore/),
  or a malformed [killCursors](https://www.mongodb.com/docs/v8.0/reference/command/killCursors/)
  array. Also reject a one-element array containing a BSON int32
  where the [release declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/kill_cursors.idl#L39-L45)
  specifies int64. The same handle must yield identifier 7, then
  an empty batch and then identifier 2 after insertion. Require
  exactly this cursor in the killed list, the other three lists
  empty and code 43 on subsequent continuation. A new sorted read
  must return all four records. These histories use a positive
  batch size. The [IDL lower bound of zero](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/getmore_command.idl#L56-L63)
  alone does not specify the behavior of a zero-sized continuation.
* Use an ordinary collection with three rows and a secondary
  index. After rejected size, concern or destination options
  require the same rows, indexes and uncapped status. A rejected
  [clone](https://www.mongodb.com/docs/v8.0/reference/command/cloneCollectionAsCapped/)
  must leave its destination absent. After the typed clone,
  insert different rows into the two collections. Require the
  destination to have the byte limit, only the original rows and
  its own later row, and just the primary index. Require the
  ordinary source to retain both indexes and only its own writes.
* On [conversion](https://www.mongodb.com/docs/v8.0/reference/command/convertToCapped/)
  test [missing and overflowing sizes](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/convert_to_capped.js#L25-L38)
  separately. Require codes 72 and 2, respectively. After a valid
  conversion check the capped flag, byte limit, retained rows,
  one later write and removal of the secondary index.
* For a [time series and its buckets](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/clone_collection_as_capped.js#L21-L43)
  require clone errors 166 and 20, respectively. On conversion
  require one of [the two published codes](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/convert_to_capped.js#L40-L53)
  for the logical series, and 26 for a missing collection.
  Recheck the public time field and the absence of each new name.

### Plan cache and query settings option types

The [shape controls](mongo80/shape_option_pairs.py) cover 24 listed
options on five commands. Use the same shape definitions and the
same result predicates on raw commands and the C database command.
Reject a generic binary substitution at each of 19 constrained
paths. The other five paths are comments. Require a server code and
nonempty message at each command error. If two operations fail in
one program, compare the C error for each to its own reply.

1. On a standalone, set two [index filters](https://www.mongodb.com/docs/v8.0/reference/command/planCacheSetFilter/)
   differing in whether they specify French collation. Use a numeric
   equality predicate, a descending sort and an inclusion projection.
   Change the predicate constant for the tested command. Reject
   binary query, sort, projection or collation on each of the two
   clear commands and on filter installation. Also test binary
   `indexes` on installation. Both original filters must still be
   visible. The typed control must replace or remove only the French
   filter for the corresponding filter operation.
   [Clearing plans](https://www.mongodb.com/docs/v8.0/reference/command/planCacheClear/)
   must keep both filters. Require an empty plan cache in this
   unqueried fixture.
2. On the same shapes, reject an [unbound variable](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/index_filter_commands.js#L365-L381)
   on a filter change. On a plan clear require [BadValue](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/plan_cache/plan_cache_clear.js#L162-L177)
   for an unknown operator, sort without query or projection without
   query. Contrast the latter two with their query-bearing controls
   and a clear without shape components.
3. On a private replica member start with no [query settings](https://www.mongodb.com/docs/v8.0/reference/command/setQuerySettings/).
   Test the entire index hint array, the hint namespace, its database
   and collection fields, the
   allowed index array, framework and rejection switch individually.
   Also reject an unsupported framework string and an initial
   `{reject: false}` with no other setting. After each rejection
   require an empty inventory. On the valid request bind the shape
   hash and check the debug shape, settings and representative
   query. With rejection enabled require code 411 at a different
   threshold. With an index hint and the classic framework require
   the matching rows. [Remove by shape](https://www.mongodb.com/docs/v8.0/reference/command/removeQuerySettings/)
   with another threshold, verify the empty inventory and repeat
   the read successfully.

### Role and user option types

The [role member controls](mongo80/role_members.py) use the same
four operations on users and roles, namely creation, update, grant
and revocation. The [role grammar](https://www.mongodb.com/docs/v8.0/reference/command/grantRolesToUser/#roles)
permits a local string or a document with both `role` and `db`.
Require each element to satisfy the grammar. A non-role integer,
an empty document, a missing component or an empty component must
fail. Also place the integer after a valid local name. After each
error, inspect the unchanged public state before issuing the next
request. These [published user cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/user_management_commands_edge_cases.js#L155-L187)
and the common [element declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/auth/auth_types.idl#L49-L65)
motivate separate tests for each operation.

End each sequence with a qualified document for the local role.
Require the same state transition as for the string spelling,
including the account UUID where one already exists. The C path
observes redacted createUser and updateUser command bodies. This
test uses only public metadata on an isolated database.

In the [inheritance controls](mongo80/role_graph.py), give each
of three roles its own collection privilege. The second inherits
the first, and the third inherits the second. After each attempt
read the direct edges, transitive closure and privileges of all
three roles. Check self-reference at creation, replacement and
grant, two longer cycles, absent parents or subjects, empty
incremental edits, regrant and revocation of an unheld privilege.
Remove a real edge and restore it with a qualified name. Require
the graph to change and then return to the initial state.

The [role-specific examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/role_management_commands_edge_cases.js#L208-L227)
require success when revoking a nonexistent or unheld role.
Test both qualified cases, then a mixed array. The example leaves
open whether a complete pair of strings with one empty component
can denote a missing role. Keep the nonempty-name prediction.
Independently check for successful revocation of an absent edge
on those two inputs only. Require unchanged state either way.

The [identity histories](mongo80/identity_option_pairs.py) exercise
the eight user and eight role commands in the [release declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/user_management_commands.idl#L101-L410).
The manual lists 71 option cells and 70 distinct paths. It lists
`createUser.digestPassword` twice. For 51 paths use this sequence
on a fresh local database, once on the wire and once through the
simple C database command.

1. Set up a local role with a collection privilege. When the
   subject already exists, also set up its original public
   metadata and bind the user UUID on an explicit name lookup.
2. Replace just the tested option with generic BSON binary.
   Require a command error with positive code and nonempty
   message. Forbid a result list, cursor, item or concern error
   and any role fragment. Read the public state again.
3. Send the typed request. For writes, check the role graph,
   privilege sets, address lists, visible user metadata or
   removal count as applicable. For listings, vary visibility,
   built-in inclusion or a filter and require unchanged state.
   Require the original UUID on each later lookup of an
   existing user, including a password-bearing update.

The binary substitution is outside the [numeric and Boolean domain](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/basic_types.idl#L125-L136)
of `safeBool`. Test the outer restriction array and both
[inner arrays](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/auth/address_restriction.idl#L43-L52)
separately. Use the [role listing](https://www.mongodb.com/docs/v8.0/reference/command/rolesInfo/)
switch for privileges without ruling out the separate fragment
form. The [user filter](https://www.mongodb.com/docs/v8.0/reference/command/usersInfo/)
selects one of two local accounts.

The other 19 paths have positive coverage in this suite. Comments
permit any BSON value. Each password input is freshly generated
on a disposable deployment. Keep `showCredentials` false and
require credentials to be absent. For both successful and rejected
account creation and update calls require an [empty monitored
command body](https://specifications.readthedocs.io/en/latest/command-logging-and-monitoring/command-logging-and-monitoring/#security).
The event still identifies the command and database. Give it no
credit for API field absence or any other hidden request fields.

### Collection and database option types

The [catalog option histories](mongo80/catalog_option_pairs.py)
cover all 38 listed rows for [create](https://www.mongodb.com/docs/v8.0/reference/command/create/),
[listCollections](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/),
[listDatabases](https://www.mongodb.com/docs/v8.0/reference/command/listDatabases/),
[renameCollection](https://www.mongodb.com/docs/v8.0/reference/command/renameCollection/),
[drop](https://www.mongodb.com/docs/v8.0/reference/command/drop/) and
[dropDatabase](https://www.mongodb.com/docs/v8.0/reference/command/dropDatabase/).
Use different private databases for the wire and monitored C cases.
Require two successful comment forms on each command, and isolate
one malformed binary value for each of the other 32 options.

Seed the source and use a fresh name for a collection or view.
A rejected declaration leaves that name absent. After the typed
command check the stored settings, the kind of object, the filtered
view rows when applicable and all original source rows. Keep related
options together. Supply the size for a capped collection, match
both custom time series intervals and use a validator with each
validation mode. Preimage capture and encrypted field declarations
use a replica set. Check the full collation defaults and the schema
of the single declared encrypted field. Command-only fields must
be absent from the stored options.

Observe an exact name and type for a collection listing with
`nameOnly`. A corresponding database listing reports only the name.
Test the authorization flags on the access-control-disabled profile.
Bind the source UUID before a same-database rename. Verify its
preservation and check the competing document and the source rows after
a failed replacement. For an occupied target, require the old source
contents to replace the destination on a successful rename.
Verify that a rejected drop leaves the name visible and the original
rows readable. A successful drop must remove its own name.

The [rename declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/rename_collection.idl#L45-L55)
also permits a target UUID. The binary rejection uses subtype zero
and a five-byte value outside both forms. The boolean control does
not establish UUID admission.

### Index command option types

The [index histories](mongo80/index_option_pairs.py) isolate the 26
typed rows of [createIndexes](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/),
[dropIndexes](https://www.mongodb.com/docs/v8.0/reference/command/dropIndexes/)
and [listIndexes](https://www.mongodb.com/docs/v8.0/reference/command/listIndexes/).
They also check a string and a document for each of the three comment
rows. Both successful builds or removals with comments name distinct
indexes. Each history uses one collection. Use a replica set for a
majority commit quorum. Use a standalone for the other options.

For a type rejection replace precisely one slot with BSON binary,
including when that slot is the index array itself. Require command
failure, then list every index. A failed build must leave only the
identifier index. A failed drop must leave the named index in place.
Check the counts from the successful control. Inspect the resulting
complete set of definitions in an exhausted cursor with the expected
namespace. Verify the version and key order as well as the options,
including expanded collation defaults, text weights and language,
the normalized text key, geo levels and coordinate bounds.

The [release declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/create_indexes.idl#L73-L183)
include numeric and boolean conversions. The binary cases test a
disjoint input type. They make no assumption about all possible
numeric coercions. The [listing declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/list_indexes.idl#L41-L169)
and [text index examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/fts/fts_index.js#L151-L168)
supply the stored form. Check every command and reply again through
the simple C database API on a different collection.

### Write command option types

The [single-option writes](mongo80/write_option_pairs.py) cover all
68 listed options of [insert](https://www.mongodb.com/docs/v8.0/reference/command/insert/),
[update](https://www.mongodb.com/docs/v8.0/reference/command/update/),
[delete](https://www.mongodb.com/docs/v8.0/reference/command/delete/),
[findAndModify](https://www.mongodb.com/docs/v8.0/reference/command/findAndModify/)
and [bulkWrite](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/).
Use the [release statement types](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/ops/write_ops.idl#L254-L353)
and [bulk namespace and operation definitions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/bulk_write.idl#L60-L224).
The four [bulk field refinements](mongo80/fields.py) also apply.
Use an empty encrypted field list for the namespace metadata control.
It tests the [schema envelope](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/crypto/fle_field_schema.idl#L388-L400)
on a plain insert. Encrypted writes have their own profiles.

Seed two rows with different identifiers. For each of 63 constrained
options replace only that field with binary of subtype zero. Keep
statement keys in order. A mistyped array yields no child fields.
Require a positive command error with a nonempty message, no cursor,
no item errors and no concern error. Read both original documents in
identifier order immediately after the error. Submit the valid request
and check the new collection contents in the same order. For the five
comment rows use a document and a string on disjoint identifiers and
verify the effect of each successful operation.

Check the affected count, the modified count where applicable and the
exact returned image for the atomic write. Use a bound selector for
`let`, a pipeline for statement constants and a positional update that
changes only one array element for `arrayFilters`. For a bulk write
check all six counters and the closed cursor. A successful item has
index zero and an affected count of one. The `errorsOnly` control
requires an empty batch. Run the same five steps on a separate
collection with the monitored simple C database command. Check the
outgoing field and bind the C error code to the server reply.

### Write parser and topology boundaries

The [release delete tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/ops/write_ops_parsers_test.cpp#L461-L497)
require `FailedToParse` (9) for the numeric values −1, 2 and 0.5.
Send each in the body and in a kind-1 document sequence. Also use
the body with the monitored C command. Verify both rows survive each
failure. For the same selector, a valid one deletes the unique match
and a valid zero deletes both matches. Require the affected count and
the exact final rows. Only 0.5 violates the BSON integer type in this
group. The two integers test the value domain.

The [manual](https://www.mongodb.com/docs/v8.0/reference/command/delete/)
requires an integer zero or one. The [declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/ops/write_ops.idl#L45-L53)
delegates parsing. The numeric examples leave the code for a binary
input unspecified. Keep the separate binary rejection prediction and
all its readbacks, regardless of the numeric results.

The [8.0 topology limits](https://www.mongodb.com/docs/v8.0/core/queryable-encryption/reference/limitations/)
exclude standalone servers from Queryable Encryption. Run the
positive namespace metadata control on a replica set. Separately
test rejection of the identical typed request on a standalone.
This rejection is inferred from the restriction. No specific error
code is required. Also exercise a [declared schema](mongo80/write_boundaries.py)
on a replica set with both state collections, the support index and
one declared field. Compare binary with complete namespace metadata
on the same plain insert. Verify the application rows and both empty
state collections. The test performs no encryption or key lookup.

For the C [simple database command](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-database.c#L181-L207),
pass no read preference. A direct connection to a replica member
uses the [Single topology rule](https://specifications.readthedocs.io/en/latest/server-selection/server-selection/)
for OP_MSG. Require the driver to add
`$readPreference: {mode: "primaryPreferred"}` on the started event.
This generic command path also applies to inserts and index builds.
On a standalone require omission.

### Read command option types

The [single-option histories](mongo80/option_pairs.py) cover all 49
option rows of [find](https://www.mongodb.com/docs/v8.0/reference/command/find/),
[aggregate](https://www.mongodb.com/docs/v8.0/reference/command/aggregate/),
[count](https://www.mongodb.com/docs/v8.0/reference/command/count/) and
[distinct](https://www.mongodb.com/docs/v8.0/reference/command/distinct/).
For 45 constrained fields supply a BSON binary value of subtype zero
in a command whose other fields and namespace match a valid control.
Require command rejection with a positive code and nonempty message.
Forbid a result cursor, item errors and a write concern error. The
[release parser tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/idl_test.cpp#L321-L362)
support type rejection. Custom parsers and numeric converters can
use different error codes. Use two positive controls for the four
unrestricted comment rows, a string and a document with a nested array.

Seed two rows with distinct identifiers and a common scalar field.
Constrain reads by identifier or specify a unique order. Check the
returned documents, count or distinct values and read the complete
collection in identifier order. Use a separate writing aggregation for
each of `writeConcern` and `bypassDocumentValidation`. The [merge](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/)
destination must be empty immediately after the malformed command
and contain the single selected row after the valid control.

Use an independent collection for the monitored C database commands.
Require the supplied option on the command-started event. For a
server error require the false return, error domain and code from
that same reply. The independent suffix uses fixed request fields
and consumes no reply-derived handles. A decoding failure still
stops the history.

### Preferred reads in writing aggregations

The four [output programs](mongo80/preferred_output.py) use
`readConcernLevel=local` and `w=1` on a one-member replica set.
At the requested collection or database set `secondaryPreferred`
with a 600-second staleness limit. Pass no per-command override.
Require the command event to preserve both concerns and the preference,
including the int64 staleness limit. An eligible 8.0 aggregation
can [read from a secondary](https://specifications.readthedocs.io/en/latest/server-selection/server-selection/).
The one-member profile checks the primary fallback and makes no
claim about selection between several eligible members.

For collection sources, filter and sort the seeded rows. For database
sources, start after an observed cache refresh and create a local session
with an acknowledged write. Limit the source to one record, replace its
identifier with 1, then project just that field. Each pipeline ends in
`$out` or `$merge` into a fresh collection. Expect an empty cursor and
the exact projected documents in a separate sorted read.

### Unacknowledged index hints

The [programs](mongo80/silent_hints.py) cover an index name and a
key pattern in update, replace, delete, find-and-modify and collection
bulk calls. Select the published collection handle by its entity ID.
The same namespace can occur with different write concerns. Set
`w` to zero on the handle used for the invocation and verify that the
driver regards it as unacknowledged. Pass the original hint to the
statement or to the find-and-modify command. No session or transaction
number is present. A return from the driver reports submission.
Require an empty reply with no image or write counts.

In each of 26 driver scripts inspect the [OP_MSG flags](https://specifications.readthedocs.io/en/latest/message/OP_MSG/#moretocome-on-requests).
Require `moreToCome`, one body, a named sequence for update and
delete, and no sequence for find-and-modify. Send no application
reply. Reject a second operation. In separate deployment histories
seed the published rows with an acknowledged call. After the
unacknowledged call, read the row with identifier 1, which the
predicate excludes. The response must belong to this read. Leave
the effect on matching rows unspecified.

### Raw write error documents

For a single insert, update or delete command rejected with code
8, [the C write implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-command.c#L1136-L1140)
retains the raw document in `errorReplies`. Require one element
with all sent fields intact and an unsuccessful public return.
For the one-insert collection bulk, require server ID zero. Each
script accepts one application request with the named payload
sequence and no retry on the standalone profile.

For the [database aggregation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/aggregate-merge-errorResponse.json#L43-L87),
seed two rows and generate a single inline document with the
second identifier. Use `whenMatched: "fail"`. Require code 11000,
the primary key pattern and that second key value in the command
failure. In the C history iterate the cursor to exhaustion, require
zero rows and inspect the [cursor's error document](https://mongoc.org/libmongoc/current/mongoc_cursor_error_document.html)
before destruction. Each history requires its complete initial
state on readback. This single-input rule makes no rollback
claim for earlier writes in a multi-input pipeline.

### Client bulk error programs

The [published errors](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/client-bulkWrite-errors.json)
exercise three kinds of failure. In the [executable model](mongo80/bulk_failures.py),
the caller's original zero-based operation index is stable throughout.

1. Before submission, reject an empty list and incompatible combinations
   of unacknowledged writes with verbose results or ordered execution.
   The default is ordered. No command event or partial result is allowed.
2. In the published delete predicate, an unbound `$$id2` produces
   item error 17276 without changing the selected data. In an ordered
   list end processing there. Unordered point deletes of distinct
   integer identifiers continue. For these single-batch cases,
   return a partial result exactly when at least one item succeeded.
   Verbose results include the successful operations under their
   original indexes. The summary remains available with verbosity off.
3. In separate [driver-only scripts](https://specifications.readthedocs.io/en/latest/crud/bulk-write/),
   check one admin request with one body and both `ops` and `nsInfo`
   document sequences. A generated ObjectId must be the same on the
   socket and in the monitored event. A rejected command carries the
   command error and its reply with no successful operation. A successful
   insertion with a concern error retains its verbose result alongside
   that error. The peer supplies protocol inputs directly. It has no
   database, failpoint or imported trace.

### Published update programs

In an [update pipeline](https://www.mongodb.com/docs/v8.0/reference/command/update/#update-with-an-aggregation-pipeline)
run every stage on the previous stage's output. A promoted subdocument
can lack an identifier. For an existing document, preserve the original
`_id` when the final output omits it. The identifier stays absent
through intervening stages. An explicit change of identity and an
upsert missing its identity remain outside this transition. The
[five programs](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/updateWithPipelines.json)
exercise ordinary updates, find-and-modify and collection bulk writes.
The driver must send a BSON array for each pipeline.

For a nonempty document in the [validation cases](mongo80/update_programs.py),
the first key must start with `$` for an update and must lack that
prefix for a replacement. The direct call reports a local invalid
argument. A rejected append leaves the builder empty. Destroy the
builder without executing it. All nine cases require zero monitored
commands between the acknowledged seed and the final sorted read.
Besides the namespace binding, preserve the predicates and document
arguments exactly. Check the complete original collection after
rejection, including rows outside the predicate.

### Literal keys in stored documents

Treat a stored BSON name as one string. Apply the [field-name
restrictions](https://www.mongodb.com/docs/v8.0/core/dot-dollar-considerations/)
to the chosen operation. The [model](mongo80/stored_keys.py) covers
unindexed, ordinary collections and acknowledged writes. Its bounded
name domain adds dotted ASCII identifiers and the example names
`$a`, nested `$b` and nested `$db`. Query paths and update operators
retain their own grammar. A replacement cannot have a top-level
operator. An insert can carry a top-level `$a`.

For a pipeline assignment to an object O at literal key k, evaluate
the input and value against the pre-stage row. Replace or append the
single pair for k and preserve the remaining pairs. An embedded
assignment changes only the named child. In a read, [`$getField`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/getField/)
looks up exactly k. Evaluating `$a.b` as a path in a document with
only a literal `a.b` yields missing. In a projection that omits
the output field. A dollar-prefixed name is passed through `$literal`.

The [inputs](inventory/stored_keys.jsonl) retain the initial documents
and arguments of 44 programs across 11 pinned suites. Check the
command event, the specified counts or pre-image and a full final
read. Only the private namespace changes. For a single embedded
identifier, use an isolated insert followed by an unfiltered read.
The [identifier rules](https://www.mongodb.com/docs/v8.0/core/document/#the-id-field)
exclude a dollar-prefixed subfield. Require a server write error
and no row. The [pinned dotted identifier example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/insertOne-dots_and_dollars.json#L379-L441)
and the [server release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/field_name_validation.js#L21-L26)
both require successful insertion and literal storage. Score the
manual's general prohibition separately on the C return and the
subsequent read. For a dollar-prefixed identifier field require
[code 52](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/field_name_validation.js#L52-L54)
including [one level deeper](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/embedded_dollar_prefixed_field_validation.js#L13-L15).
Verify that an embedded field named `_id` under an ordinary parent
does not receive the top-level restriction. General BSON
identifier equivalence, reserved metadata names, indexes, shard
keys, schema validation and unacknowledged writes are out of scope.

### Estimated counts and session projections

For [estimated count](https://www.mongodb.com/docs/v8.0/reference/method/db.collection.estimatedDocumentCount/)
on a clean, quiescent standalone, send `count` without query, skip
or limit. Copy explicit time limits and comments. Require an int64
result, zero for the absent target and the view pipeline's output
cardinality for a view. For the [published view](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/estimatedDocumentCount.json#L277-L354),
drop the destination, create the view and count it in order. Check
each started command against the same private namespace. Preserve
the native drop outcome. The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1184-L1227)
accepts a successful drop or server error 26 during setup.
The [C implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L484-L532)
rejects explicit sessions before submission. On failure require
minus one. The [isolated peer](mongo80/estimated.py) checks
the published error code and connection loss with retries disabled.
No estimate accuracy claim extends to orphaned data or crash recovery.

The two database-level aggregation examples use an unauthenticated
replica member each. First create a distinct probe session, refresh it
and wait until its UUID is visible via `$listSessions`. End the probe.
This places the measurement after an observed [periodic cache
refresh](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/listLocalSessions/).
In that fresh interval establish a cached session with an acknowledged
write. Aggregate on `admin` starting with `$listLocalSessions`.
Select one opaque record, add a constant, and exclude everything
else in the final projection. The result is independent of the
session chosen. Check both omission and explicit enablement of
`allowDiskUse`. An empty projection fails immediately. Only the
probe's shared-store read can wait for synchronization.

### Buffered client cursors

For the [ordinary cursor](mongo80/cursor_client.py), keep the caller's
position, end of the buffered batch and server handle separate. The
first `next` sends find. A negative [limit](https://mongoc.org/libmongoc/current/mongoc_cursor_set_limit.html)
sets a positive wire limit with `singleBatch`. Once primed, a limit
setter returns false. The [batch setter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L1264-L1300)
updates the stored size even after iteration starts. Buffer hits require
no command. At the next refresh cap the new positive size by the
remaining positive limit. Require the previously bound handle.

The final batch clears the server cursor ID on arrival. While in the batch,
`more` can still be true. Advancing beyond the last row returns false
and clears the current row without error. A further attempt produces a
local cursor error in [libmongoc 2.6.1](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L1102-L1112).
Destroying the exhausted cursor sends no kill. All these observations
use public calls and started events, without access to driver internals.

The selected server has a separate opaque identifier. Bind it from
the client's server description on a single endpoint. The
[setter](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L1341-L1367)
rejects zero and any second assignment. After execution check the
identity and host against the configured endpoint, including at EOF.
For an open ordinary find, [clone the query](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_cursor_clone.rst#L19-L27)
and retain two owned handles. The copy begins unselected, retains the
filter, order and batch size and can change its size independently.
Its first advance sends a new find. The original continues within
its own batch and uses its original cursor ID on refresh.

The [reply constructor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor-cmd.c#L125-L164)
consumes a heap-owned BSON reply. A completed batch is local, even
when empty. A missing cursor, a completed cursor without a batch,
an open cursor with a malformed namespace or an open cursor without
a server ID produces a failed handle. Check the error before and
after the attempted advance, require zero cursor ID and destroy
the handle without network traffic. This excludes successful
continuation from a supplied open reply and exhaust cursor clones.

### Collation

Use the [operation setting](https://www.mongodb.com/docs/v8.0/reference/collation/)
when present, then the collection default, then binary equality. Indexes
resolve their own setting on creation. A different comparison for a
query never changes unique-key enforcement. The [finite model](mongo80/collation.py)
checks direct equalities on present scalar fields and preserves the
original strings in every returned document. Its French vocabulary uses
ASCII letters and precomposed e-acute. Strength one removes case and
accent distinctions. Strength two retains accents. Strength three
retains both. Case level restores case distinctions at the first two
strengths. The [examples](mongo80/collation_cases.py) include the
manual's restaurant query and a nonmatching control. For `en_US` use
the [digit-run rules](#numeric-string-ordering) for selection and sorting.
Require a unique final sort field. For English words use the ASCII
letters alone. Primary and secondary strength without case level
ignore case. Tertiary strength or a requested case level preserves
it. The following profiles add finite linguistic comparisons.
General ICU ordering and normalization, additional locales and collated
date comparisons remain open.

For [distinct values](https://www.mongodb.com/docs/v8.0/reference/command/distinct/),
let *C* be the explicit comparison, or the collection default,
or simple binary equality. Apply the predicate under *C* first.
Collect scalar path values from matching documents only. Expand
immediate array elements and skip missing fields. Retain an explicit
null. Partition the values by *C*, keeping separate sets for strings,
integers and null. For every nonempty class require exactly one
returned member that occurred in that class. Do not order the result
or choose an arbitrary winner in advance. A spelling missing from
the selected rows fails even when its comparison key is present.

The [histories](mongo80/collated_sets.py) apply this rule before
and after index construction. They cover the [8.0 English cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/collation.js#L504-L552)
and French accent and case differences. For the [C driver](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1936-L1976),
put a requested collation in `opts` of
`mongoc_collection_read_command_with_opts`. Require the same document
on the started command and its absence for an inherited comparison.

#### Additional BSON serializers

[The shape table](mongo80/idl_shapes.py) identifies named
serializers whose release declarations delegate parsing through
`any`. Each entry starts with the pinned declaration and includes
the additional manual, driver or test sources for its predicates.
Run `coverage --details` to see `declarations.customParsers` and
the matching parser names in individual input domains.

The labels `object`, `string` and other BSON names check physical
type. `documents` requires an array whose elements are documents.
`limit` checks the delete selector values zero and one. The labels
`unset` and `asUserFragment` match only those literal strings.
An accepted outer shape still needs the per-command semantic checks.
For example, a string is a valid hint shape even when the named
index is absent. Unlisted forms remain custom. An outside value
paired with a predicted command error is a planned rejection.
The separate reference audit decides whether the check passed.

#### Fields accepting any BSON value

The release [element type](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/basic_types.idl#L345-L351)
and the [settings comment](https://www.mongodb.com/docs/v8.0/reference/command/setQuerySettings/)
permit any BSON type. This property applies to those two named
serializers. Other parsers declared as `any` have their own rules.

The [type histories](mongo80/declared_any.py) use a literal from
each of the [21 type tags](https://www.mongodb.com/docs/v8.0/reference/bson-types/).
The two JavaScript types are data. No command evaluates the values.

* For `find.comment`, compare each sorted batch to the same seeded
  documents. Finish with an unannotated read.
* For `setQuerySettings.settings.comment`, install an index hint and
  a framework along with the comment. Check the exact value and type
  in the reply and inventory. Check the shape hash, execute a read,
  remove by representative query and check the empty inventory.
  Use separate collections for different tags and for the wire and
  C calls. Check all comments in the C started events as well.
* On a private replica, repeat the request for replication metadata
  using each tag for `$replData`. Check the read and the metadata.
  Only the marker's presence is significant in this prediction.
* Over an internal connection to the private shard, vary the
  forwarded `querySettings.comment` on find, aggregate and distinct.
  Keep the same hint, framework and filter. Check the filtered rows
  or distinct values, then all original rows through the router.

Each release input domain in `coverage --details` lists a
`boundary` category. Credit a primary rejection first. For an
unrestricted field require a positive prediction for each literal
tag and record the individual positions under `bsonTypeExamples`.
Separate declarations that explicitly ignore their fields from
those with a competing prediction. Everything else without a
primary rejection remains open. Ignoring `$db` in the generic
parser leaves the wire framing requirement in force.

#### Checking release input evidence

The reference report records the type checks separately in
`commandEvidence.inputEvidence`. The [reader](../../../tests/mongodb/contract/input_report.py)
uses the archived declarations and the reconciled step positions.
Run `option_report.py` against the reference audit and its pinned
revision to see any unpaired paths, failed controls and missing
literal type witnesses. The asterisk denotes a generic argument.

For each predicted command error containing an outside value,
record its history, one-based step, zero-based occurrence and
outcome. Give the rejection credit only if all scheduled copies
passed. A separate count requires a successful control in the
same history, using the same command, endpoint and framing without
reopening the connection. Apply the [manual pair checks](../../../tests/mongodb/contract/option_evidence.py)
to the declared path. The control has to carry the same field
and a value within its modeled input forms. A clean private
shutdown is an eligible control. A successful envelope reporting
write errors is ineligible. The verifier records the individual
positions, including controls that failed. A type contrast alone
cannot isolate changes to server state between requests.

For the release alias `shardcollection`, require the same literal
first key in both requests and the complete registered schedule.
The canonical name alone cannot prove an alias contrast.

Keep separate counts for two other [schedules](../../../tests/mongodb/contract/input_evidence.py).
The compute control supplies a BSON writer only to the valid form.
During redistribution, a second socket submits the valid request
after the rejection and before the intervening observations or
writes. Record both its submission and reply positions. Reject
substituted histories, endpoints, feed contents or overlap windows.
The two requests must agree except for the one supplied field,
including the order of all keys. Require every primary step of
the history to pass for credit. Neither schedule adds to the
synchronous pair count.

The [restriction table](../../../tests/mongodb/contract/input_report.py)
requires an omission check for each path that has a declared type
but cannot be accepted on the ordinary request. Within one history
compare three forms in order.

1. Reject a malformed value. Check the original state.
2. Reject a well-typed value under the release restriction. For
   `create.temp` cover both Boolean values. Repeat the state check.
3. Omit only the restricted field and require success with its
   effects. For a numbered child, remove both transaction fields,
   retaining the parent UUID and owner.

Record the typed and ordinary rules, every command position and
the list of removed fields. Require the complete registered history
to match before giving omission credit. This category is disjoint
from positive controls for supplied fields.

#### Find documents and scan positions

The release [find declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/find_command.idl#L57-L65)
uses a custom serializer for nine fields. It describes an owned
document and omits empty, missing or null values. Check the BSON
shape of documents, count null as ignored, and reject strings and
binary. Other non-document forms remain custom.

The [raw and monitored cases](mongo80/declared_find_documents.py)
compare omission, an empty document and explicit null on six
manual fields plus the deprecated `$queryOptions`. Treat the null
as a release-only example. It provides no manual document credit
or type rejection. Require the typed controls to distinguish
filtering, ordering, projection, both index bounds and collation.
Verify the original rows afterward. On [natural scans](mongo80/scan_resume.py)
check the two saved position fields with string and document
inputs. Use the saved token before and after deleting its record.

For `$queryOptions: null`, the
[generic argument declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/generic_argument.idl#L172-L177)
requires a document. Use the command-specific serializer for the
primary predicate and independently check the generic TypeMismatch
prediction on the same raw response. The exception is limited to
the exact standalone request and its two predicates.

For the six manual fields check TypeMismatch independently on
the raw response as well. On all seven C calls check the started
event and both server and driver error codes. An independent
match always has its own verdict. A failed primary assertion
remains failed.

#### Private exchange and forwarded fields

The [exchange fixture](mongo80/exchange.py) uses a direct
standalone connection with the release test handshake. Replace
the entire exchange document or one of its seven fields by BSON
binary. No rejected request can return either cursor shape.
Use the ordered key range control to open two cursors and drain
their respective halves.

For a forwarded [broadcast](mongo80/split_aggregates.py), keep the
predicate, internal concerns and broadcast flag fixed. Send a
document in place of the integer statement index and require
TypeMismatch. Use the integer on the successful request and check
the source record.

The [forwarded commands](mongo80/forwarded_options.py) seed and
read through the router. Send member requests only on the private
connection after its handshake. Keep both applicable concern
documents fixed. Check the runtime constants object and each of
its five fields on five commands. For the three modifying commands
verify the original two rows through the router before the valid
write. Check the settings object, index hints, framework and optional reject
flag on three reads. Verify the typed results and router state.
These checks give no external caller permission to set the fields.

On a private insert replace the original query or collation with
an integer. Both errors precede the read of an empty collection.
With both objects present use the unchanged insert and require
the two exact records through the router.

The [sample marker histories](mongo80/sample_markers.py) use
one UUID occurrence per type check. Preserve the dispatch predicate,
original query and collation. Isolate the UUID on four reads and
four write forms, the two original documents on the writes, and
the optional shard key update flag on the three update forms.
Verify the typed result and final router contents. Keep the
existing sampled query witnesses and the two-item write controls.
The bulk control checks write effects only.

#### Time series writes and supplied upserts

For [bucket rewrites](mongo80/bucket_rewrites.py) keep the private
connection and bucket namespace constant. Reject the optional Boolean
examples on the four write commands and the bulk namespace entry.
For dropIndexes use binary against its plain Boolean. Check the
logical index again through the router before the accepted drop.
Read the resulting measurements through the logical namespace.

For [supplied upserts](mongo80/supplied.py) send the same malformed
and valid option values as body arrays and as document sequences.
Require an empty collection after each failed update or bulkWrite.
Then check the supplied document, matched pipeline update and
subsequent no-op with the same framing.

#### Shared request fields

For each [private metadata contrast](mongo80/declared_shared.py)
replace one leaf with BSON binary. Keep the connection, namespace,
concern and session fixed. Check seven metadata fields on a primary
or shard, two version objects on both find and bulkWrite, the
routing cache selector and three transaction participant fields.
The common request declaration leaves some entries untyped. Use
the more specific generic argument declaration to predict rejection.
Preserve the separate audit metadata predictions.

For configuration and topology clocks send the wrong type on
the internal connection, then echo the timestamps learned from
its greeting. Compare malformed client metadata, audit roles, user,
help and default time flags with the corresponding valid values.
Check the original documents on the ordinary router connection.

Vary only the targeted preference field before a valid count and
ordered read. Check mode, tags, maximum staleness, hedging and
pretargeting separately. Compare a binary concern level and an
unknown provenance with a client-supplied majority concern.
For Stable API parameters use a valid ping after each malformed
parameter and finish with all parameters omitted.

For [command staleness](mongo80/request_metadata.py), hold the mode
and query fixed on a private router. Compare int32 with int64 seconds.
The [release parser tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/client/read_preference_test.cpp#L251-L277)
reject a negative value, the maximum int64 and a positive value
below the minimum. They accept zero and the minimum. Use 90 seconds
for that minimum. The local check covers integers up to the largest
int32 and the specific int64 rejection. It leaves intervening
larger values open. Check the mode separately. Even an in-range
positive limit is invalid with primary. The driver URI convention
that minus one means omission applies before issuing the command.

For shard versions the declaration names an object and gives
the BSON parser control over input. Check the version documents
and the generic binary contrast. Other representations remain
custom. Verify the catalog values, stale version controls and
router state on the original schedules. Only the inserted
rejection steps have independent tails in this group.

On the seven metadata reads, the
[common request parser](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/common_request_args.idl#L45-L116)
has either an unrestricted field or no entry in its non-strict
object. Check an ordinary success with the complete ordered batch
independently on each response. The typed generic rejection is
still the primary predicate.

#### Certificate command fields

The driver authentication specification provides the alternate
syntax for `authenticate`. Its release declaration requires
`mechanism` and permits omission of `user`. Both values are
strings. In [the local TLS fixture](mongo80/certificate_users.py)
keep the certificate and registered subject fixed. Replace one
field at a time with BSON binary. Require a command error and
an anonymous connection after each rejection. On that socket
require the typed command to identify the subject, the scoped
read to succeed and logout to restore anonymous identity.
Count these as alternate syntax rejections. A different string
cannot supply a type rejection.

#### Optional Boolean examples

The release uses an `any` BSON declaration with a custom parser
for `optionalBool`. The [published parser test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/idl_test.cpp#L5363-L5411)
checks both Boolean values, omission, null, BSON undefined and
the string `abc`. Treat Boolean as checked and the last three
explicit examples as outside the domain. Omission creates no BSON
occurrence. Keep the literal parser examples distinct from the
following argument grammar predictions.

For the [Boolean forms](mongo80/idl_shapes.py) use the release
description of an optional Boolean and the distinct numeric
conversions declared for `safeBool`. Treat nonnumeric non-Boolean
tags as outside the optional Boolean form. For numeric tags keep
the custom classification unless the public field specifies a
Boolean. The find syntax specifies eight such flags and aggregate
specifies `allowDiskUse`. The [argument histories](mongo80/boolean_arguments.py)
check each of those nine fields with all 21 BSON tags. Include
zero and one as int32, int64, double and decimal separately.
After the errors, require a filtered cursor with the flag false,
repeat with true for disk use, and check both original rows with
the flag omitted. The C path checks the transmitted values and
the matching server and application errors.

The [read histories](mongo80/declared_booleans.py) replace one flag
at a time on find, aggregate, count, distinct and collStats.
Require three command errors, the typed result and a subsequent
read or statistics check without the selected flag. Check both
the raw and monitored C commands. In particular, preserve the
distinction between a missing field, null and undefined.

The [write histories](mongo80/declared_boolean_writes.py) apply
the same examples to timestamp substitution in five commands.
Read the original rows after each rejection, then verify the
accepted deletion or the preserved zero timestamp. In the catalog,
isolate collation `backwards`, index `returnOnStart`, metadata
validation `strict` and `deprecationErrors`, and query settings
`reject`. Verify collection, index and setting visibility, including
the query shape hash bound by the accepted command.

In the [routing histories](mongo80/declared_routing_booleans.py),
check the command error and unchanged metadata before accepting
the typed sharding or refinement command. Keep both spellings of
the moveChunk flags in separate transfers. Check the ownership map
after every rejection, then verify boundary reads and writes on
both sides of the moved interval. Only `secondaryThrottle` uses
the optional parser on moveRange. Its `waitForDelete` is a
plain Boolean.

The [split pipeline](mongo80/split_aggregates.py) exercises four
optional flags after the release internal handshake. Retain the
same stages and concerns for each single-field change. On the
[metrics fixture](mongo80/cursor_metrics.py) check the same
examples on find, aggregate and getMore. After all three rejected
continuations, require the original cursor to return all four
remaining records and the metrics for that batch.

#### Resharding field types

The [layout histories](mongo80/resharding_fields.py) check thirteen
fields before starting a replacement. Use the same complete
request for all controls of a layout. For an interval, check
the collection and operation identifiers, range array, boundaries
and destination shard. For a registered zone, check its name
and boundaries. On the dedicated test-command profile check the
preset array, recipient identifier and both boundaries.

After every malformed request verify the old collection and
key in the routing catalog, the UUID in listCollections, the index
set, ownership and all records. Only the typed command may overlap
the observation, intervening write and commit. Check the new UUID,
ordered shard key, chunk map and applicable zone afterward. Keep
the repeated operation identifier separate from the collection UUID.

#### Placement field types

The [placement histories](mongo80/declared_placement.py) bind the
collection UUID before sharding or refining. After a malformed
command compare the original catalog identity, indexes, data and
distribution. Require the expected ordered key and UUID after
the typed command. For an unsharded collection require absence
from the sharded distribution before the successful transition.

Exercise the literal lowercase command alias with both malformed
and valid namespaces. Also compare binary and numeric values for
the deprecated initial count on an empty hashed collection. Require
the automatic single chunk on the sole shard even when the numeric
value is four. Compare the map before inserting and reading back
the two documents.

#### Query source and target types

The [query declaration histories](mongo80/declared_queries.py)
reject malformed legacy query options on count and aggregate.
On find check a binary `oplogReplay` argument followed by the
deprecated flag set to false. Compare the filtered result and the
full collection on both paths. For shard analysis, require a binary
key pattern or distribution flag to fail without metrics. The typed
analysis covers every record.
Supply an explicit primary read preference only on the wire.

In compute mode reject a malformed source array, collection name,
stream list or URL without starting a writer. Unknown storage or
file types must return BadValue. Then read the fixed
local BSON stream through both batches. On a two-shard cluster
reject a malformed passthrough document and a numeric shard name
in a separate request. Open a targeted stream,
check only the local events and read back the writes to both shards.

#### Storage field types

The [storage suite](mongo80/declared_storage.py) registers exact raw
histories for the record ID profile and the private replica.
Reject generic binary in the record ID setting at creation and
modification. Compare catalog state and data before and after
disabling the setting. For a temporary collection retain the original
UUID across the rejected rename. Check an absent destination and
compare both values of the typed `stayTemp` flag.

For replay, use two nontransactional updates restricted to the
fixture. A malformed option must leave the seeded record unchanged
and the second key absent. A well-typed empty `preCondition` still
fails with code 6711600. Without that field and with `alwaysUpsert`
true require the exact two resulting documents and per-entry results.

#### Administrative field types

The [administrative controls](mongo80/declared_administration.py)
compare typed and malformed requests on the wire and through
the C database command.

* Check parameter details, startup and runtime selection and
  visibility of named cluster parameters for diagnostics.
* Confirm only the already active 8.0 version on a private
  standalone. Check the version before, between and after the
  malformed and typed commands.
* Compare a malformed API version with a valid strict report
  containing a text index error and a clean non-strict report.
* Apply object and byte limits to three BSON records from the
  local and admin databases. Include the first record that
  exceeds a strict limit. Verify the full range and sorted data.
* Reject a malformed settings object. Require empty inventory,
  apply the typed setting, bind its hash and verify the inventory,
  removal and reads on a private replica.

#### Bulk and legacy write types

The [write controls](mongo80/declared_writes.py) use two documents,
one malformed command, a sorted read, the typed command and another
sorted read. Require a command error without a cursor or individual
write errors, followed by both unchanged documents. Check both reads
on the wire and through the monitored C database command.

For inline bulk commands check both arrays, the cursor, a descending
sort that selects the second document and an upsert for a missing
identifier. Match the per-operation result and aggregate counts.
For the inherited delete flag require exactly one deletion. For
the two findAndModify batch settings require the original value,
the modification metadata and the exact increment after the write.

#### Transaction field types

Use the [raw router histories](mongo80/declared_transactions.py)
to control transaction metadata a driver normally creates itself.
Bind a new parent session, create an empty collection and replace
one session or start field with the wrong BSON type. Use an actual
child form for a child number or UUID. Require a command error,
an empty read outside the transaction, then a typed insert and
commit with exactly one visible record.

For each of commit and abort, make the replacement in the recovery
token or its shard identifier after a valid transactional write.
Require an error and no visible write before sending the complete
token back to the original router. The driver transaction
specification allows a command error to abort a transaction.
The release tests describe the results of an implicit abort.
Neither source classifies every malformed recovery request as
fatal. Check the following disjoint outcomes.

| Transaction after the error | Optional inside read | Retry | Outside read |
|---|---|---|---|
| Still open | One private document | Successful commit | One document |
| Still open | One private document | Successful abort | Empty |
| Aborted | Code 251 | Code 251 for either finish | Empty |

Run the original schedules and a second set with the inside read.
Bind the choice to the first discriminating reply. No later step
may choose another branch. Require a second insert and commit
under the same parent with a higher transaction number and verify
the new key before ending the parent. Check the entire schedule
offline so a different shard, session or skipped read cannot
satisfy the contract.

The [outcome audit](../../../tests/mongodb/contract/transaction_observations.py)
records only the reached positions and decision labels, including
any checked prefix before a failure. Reconcile the branch and
visibility again when reading a validation report. Keep the
initial unconditional prediction at revision `857c5b5f6b`
as a separate result.

Use [finished transactions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/txns/finished_transaction_error_handling.js#L55-L128)
to check the difference between decoding an argument and looking
up the prior decision. A successful initial commit makes one write
visible and a successful abort leaves no write. Substitute generic
binary for the token or its shard identifier. In the [prepared
case](mongo80/prepared.py), commit using the saved timestamp and
replace it with the integer five on replay. The [request declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/txn_cmds.idl#L115-L144)
predict TypeMismatch if parsing precedes decision lookup. Test
that ordering explicitly. The source examples cover the type
and the decision separately.

Replay the valid decision again, omitting the timestamp on the
prepared path. Require success for commit and NoSuchTransaction
for abort. Repeat the outside read after every decision request.
These contrasts span a state transition. They give no assurance
that a still-active transaction survives a malformed request.

#### Shared read field types

The [metadata histories](mongo80/declared_metadata.py) change one
BSON type per command. On the raw connection keep the clock from
a majority write. Check rejection at each of five cluster time
positions, then require a plain read and a causal read with the
original clock and operation time. Compare the complete row sequence
and both time lower bounds. Check BSON types only for the signature.

For read concern, bind the last committed timestamp and current
term after a majority write. Reject a binary value in each time
field. For `afterOpTime` send the timestamp and term together. For
`afterClusterTime` and `atClusterTime` use the timestamp alone.
Check a majority read in the first two cases and a snapshot in the
third. Check the returned read time if present on that snapshot.
Compare every row with a subsequent plain read.

On a capped collection observe the member term and committed optime.
Reject a malformed term on either the initial find or the first
getMore. In a separate history keep the term but send binary for
`lastKnownCommittedOpTime` before supplying the bound pair.
Require the same valid cursor sequence as the typed case,
including its empty awaitData batch. On a router reject a nonboolean
hedge switch before a filtered count and an unrestricted read.

Use both the raw and C commands for an operation UUID and the two
explicit false read concern switches on a private member. Check
the error, the typed read and the ordinary read in that order.
Use raw commands for the clock, term and routing cases where
driver metadata or cursor management could change the request.

#### Typed greeting options

The [greeting controls](mongo80/declared_hello.py) issue a typed
`hello` first. Reject generic binary at one selected position.
Check the compressor list, shell, host, negotiation flags, load balancing,
an absent test user, a topology version and its two fields, and the
maximum wait. Also check a non-string compressor entry and an int32
counter in place of the required int64. Use a foreign process identifier
and zero wait in the typed topology control.

After each malformed request issue a plain greeting. Require writable
status, wire version 25, a positive connection identifier and a topology
version with the correct BSON types. On the raw socket also require the
same connection identifier and cover the internal client document and
its two declared wire versions. The C driver performs its own initial
handshake. Its monitored simple command covers the other eleven fields.

The [connection histories](mongo80/hello_fields.py) also distinguish
an invalid first greeting from a later greeting on an initialized
socket. Check a client string separately from a second valid metadata
document. The former tests the TypeMismatch prediction and the
latter must fail with ClientMetadataCannotBeMutated. Compare the
integer speculative argument with the [C monitoring example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/observeSensitiveCommands.json#L165-L241)
containing only the `saslStart` marker. Require outer success for
that document. This covers the argument type, without making any
claim about authentication. Recheck the original client metadata,
application name and connection identity after each error.

For the repeated string client, independently apply the
[release metadata test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/client_metadata_ismaster.js#L1-L7).
The published example sends an incomplete document. Extending its
order of checks to a string predicts code 186 on the initialized
socket. Keep code 14 for the type-first prediction and require
code 14 on a fresh socket. After the initial greeting has bound
the connection, a decoded disagreement does not supply any input
to the later requests. Check all subsequent observations.

#### Session selector types

Each [selector history](mongo80/declared_sessions.py) uses a private
replica. It creates one session and a separate collection. Compare
end, refresh, kill, named-user and pattern selectors. Replace a
command array or one member at a time. Check UUID, owner, child
transaction, user and role fields against the release declarations.
Keep the owner-only pattern restricted to a synthetic unused identifier.
Include the parent identifier in every user or role context pattern.

The outer pattern check requires exactly the two parent keys
`id` and `uid` under `lsid`. The nested checks handle the types
of these keys independently. An empty document or an owner alone
inside `lsid` lacks the required id. Require code 40414, check
continuation and submit the complete pair. The separate top-level
owner pattern is a valid form. Keep the manual comparison for the
UUID-only form and the explicit child selector controls.

On the wire open a sorted cursor under the new session and fetch
one row. After the rejected command require the same session and
cursor to return all remaining rows. Submit the typed selector.
Refresh accepts the child forms. End, kill and pattern selectors
reject the child with code 72. Compare all rows, drop the child
identifier and its optional transaction number together, and send
the same command with just the original parent id and owner. Check
the rows again and end the parent unless the command already did so.

For the C path bind the session UUID from a checked startSession
reply and resolve it on the same client. Check the monitored fields,
C and server error codes and a separate complete read after each
selector. Only the raw history checks the open cursor.

#### Typed privilege declarations

The [role cases](mongo80/declared_privileges.py) use unassigned
roles on the private admin database. Compare creation, replacement,
grant and revocation for each privilege shape. A wrong BSON type
in the action array, resource or its five fields requires a command
error. Check a mixed action array too. Require code 40414 for a missing
resource or action array. The [release parser tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/auth/privilege_parser_test.cpp#L72-L186)
require code 2 for conflicting selectors, a database without a
collection or bucket selector and a collection without its database.

After every rejection read the same role with privileges displayed.
Require original absence or the same direct and inherited privileges.
Apply the valid request, check the new grants, drop the role and require
absence. The C simple command exercises a separate set of role names
with the same comparisons. No role is assigned to an account.

#### Provider configuration without key operations

The three C driver configuration cases have no operations or assertion
sites. Check creation of the explicit client separately. Use the
literal public test fields, four substitutions in a mixed document,
and nine substitutions in an all-placeholder document. The
[constructor model](mongo80/kms_configuration.py) supplies fixed test
labels and the public example's base64 fields. No environment variable
or external service supplies values.

Install a callback which always refuses a transport request. Require
zero calls to it and zero database commands. After setting the
provider document the adapter allows only client construction and
destruction of the two handles. Check the options can be destroyed
before the client. Omit each of the key vault client, namespace and
providers document separately. Require a null constructor result,
the client invalid encryption argument code, the applicable message
and destruction of the options alone. These observations establish
no key service or credential behavior.

#### Local schemas and stored BSON

For a schema supplied only to the automatic client, start with an
ordinary empty collection. Five published cases share one literal
string insertion. The case named null actually inserts Boolean true.
Require each distinct literal document, identifier and type on an
unfiltered storage read. Keep all six client errors and each original
outcome in the conditional inventory.

For the server-side validators use the two published encrypted
documents. Test an array assignment, an insert with an integer
identifier under the separate encrypted identifier schema, an array
insert and an insert with timestamp zero. Require error 121 for item
zero and in the C error. An omitted identifier must reach the command
as an ObjectId. Read the empty identifier collection after its failure
and the original documents after every operation.

On those documents require the text lookup to fail without a text
index, the published constant true function to return both records
and the distinct operation on the absent path to return no values.
These [storage programs](mongo80/classic_storage.py) never run the
original automatic analysis or use its error as a server prediction.

#### Ordinary operations on encrypted documents

Use the public stored BSON and the published validator in an
isolated replica. Run the [C controls](mongo80/classic_controls.py)
on a plain client. No operation reads keys or connects to a provider.

* A literal string equality on the randomized path matches neither
  a binary value nor an absent field. Require zero count, no distinct
  values, no find results and no matched, changed or upserted rows.
* For an upsert of a literal string on the alternate-name path,
  require validation code 121, no identifier and an empty collection.
  For a rename of the encrypted string to the randomized path,
  infer from the [subtype checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/json_schema/encrypt.js#L10-L18)
  that the existing encrypted string satisfies validation. Require
  the same bytes at the new name and absence at the old name.
* Require the C update method to reject a document without operators
  before sending any command. A database aggregate starting with
  `$currentOp` must reach the server and fail outside `admin`.

Read back all stored rows. Keep the automatic examples, provider
requirements and rejection texts separate. The published fixed
operation identifier for `killOp` stays out of live commands.
The [owned interruption history](mongo80/interrupt.py) checks the
database restriction with a handle identifying its own blocked write.

The [command classification control](mongo80/crypt_commands.py)
passes two published command documents directly to the local
`mongocrypt_ctx_encrypt_init` function used by libmongoc. Start
and finish with a fresh context for `ping`. Expect the ready
state, successful finalization, the original command and the done
state. Between them require the published client error for
`killOp`, an error state, no finalization and no output. No step
may produce a command event. The adapter has no database handle
in this function. It never services requests for external analysis,
collection information, keys or providers.

Run the control through `--suite queryable`. Count three library
contexts separately from libmongoc methods and database commands.
Keep the original automatic encryption and AWS case gated. This
control covers local command classification only.

#### Data key provider selection

The [provider contexts](mongo80/key_contexts.py) check the initial
library state from all nine external createDataKey configurations.
Keep the published provider names, region, location, master field
sets and delegated setting. Substitute synthetic key identifiers,
provider settings and credential labels. Configure only one provider
at a time. The first operation must request KMS, with one pending
context, the selected provider name and length, expected endpoint
and a positive response byte count. Change only the requested
provider between default and named forms. Require the missing
provider error naming the unconfigured form.

The libmongocrypt 1.21.3 public header lists four base names for
the provider getter. The release passes the full identifier to the
context. Check both requirements independently on the four named
cases. Use `--suite queryable`. The adapter never reads the KMS
message, opens a connection, feeds a response, returns a data key
or writes to the vault in these histories. Keep every original
successful provider operation and insertion assertion gated.

#### Rotation predicates and preserved data

The [rotation histories](mongo80/rotation_filters.py) use every
published nonempty multi-provider filter, including the delegated
alias and the named provider equality test. Keep the alias arrays
and use newly created local keys. Check the selected rows before
rotation. Match unordered writes by the UUID bound at creation.
Require exactly one fresh wrapped value per match and inspect the
bulk counts. Compare the full vault, including all untouched keys.

Use independent handles to create keys, encrypt by alias, rotate
to `local:name2`, and decrypt by UUID. This prevents a cached key
from satisfying the final check. These controls test predicates,
write semantics and preservation of the original data under local
providers. The source fixtures' remote operations stay gated.

The [destination failures](mongo80/rotation_failure.py) keep the
published local key, empty predicate and destination provider.
Supply synthetic labels and a fixed loopback endpoint in place
of each remote target. On the OpenSSL build require the callback
to refuse all four attempts before transport. Check for a majority
read, a stream error with the callback reason, no update or bulk
result and the unchanged original vault document. A provider's
remote refusal of the published invalid master key remains gated.

#### Lookup by UUID and alias before a provider request

The [lookup histories](mongo80/provider_lookup.py) retain all ten
published classic provider cases' key documents, selectors and value.
Use explicit deterministic encryption for the lookup. Select by
alternate name in the two explicit token examples and by UUID in
the eight schema examples. Load the two KMIP rows together and
require only the selected one. Check the full filter with both
branches, including the empty list, before and after seeding.

The direct library call receives a pinned document or no document.
The private MongoDB majority read independently checks that the same
predicate selects exactly those rows. No database output becomes a
library input. A missing key must fail before KMS. With a key present
stop at the first pending provider. Use synthetic AWS credentials with
a sample session token or the published invalid token, fixed token
labels for Azure and GCP and a local endpoint for KMIP. This covers
selection and dispatch preparation only. Leave remote authentication,
key service responses and automatic analysis gated.

#### Plain commands on encrypted fields

Use a separate client without query analysis or decryption to
send the original integer zero to a field declared for unbounded
double or decimal ranges. On insertion require validation error
121 for item zero, no inserted identifier and an empty collection.
On a sorted range lookup require no match. Repeat the lookup after
inserting a valid zero with the explicit C API. The plain client's
numeric predicate still cannot match the stored BSON binary value
under [type bracketing](https://www.mongodb.com/docs/v8.0/reference/bson-type-comparison-order/).
An unrestricted read with automatic decryption must recover exactly
one zero in the declared BSON type.

For an unindexed string insert the published value using explicit
encryption. Send the original string equality on the plain client.
Require an empty result, the original value after decryption by
identifier and exactly one binary field value in storage. All five
automatic query analysis errors remain gated.

#### Validator and partial index controls

For a local schema and for an encrypted field map, the published C
driver cases expect automatic analysis to reject an equality on the
encrypted path. Keep that expected client error gated. Separately
exercise the last operation with query analysis explicitly disabled.
The [release cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/fle2/implicit_schema_validation.js#L427-L446)
allow conflicting validation rules at creation. Infer that the server
can store the predicates here. This inference does not imply that a
write can satisfy both rules.

* For `create` and `collMod` require the equality validator on
  the exact path used by the published comparison.
* For `createIndexes` require the named index, key and partial equality
  predicate as well as the original indexes.
* Check each monitored command. Inspect the full catalog from a second
  client and include the two state collections on the mapped path.
  Keep both clients on the isolated replica, with no inserted data.

#### Types in encrypted field metadata

The [metadata controls](mongo80/declared_encryption.py) use a synthetic
UUID, a range configuration and ordinary public data. Replace one
field at a time with generic BSON binary. Require a positive command
error. The simple database command must expose the original field and
return the same server code. These cases need no key lookup, encrypted
payload, external credentials or automatic query analysis.

* On creation check both state collection names, the array of fields,
  its four members and every range option under both the object and
  single-element array forms. Require absence of the data collection
  and three state names after failure. For the retired cache, the string
  form must also fail. Omit that field for the successful control.
  Inspect the complete stored schema.
* In ordinary operations compare the version, schema map and processed
  flag. Put these fields inside the namespace entry for bulkWrite.
  For other commands also check the parent document. Read back public
  rows and both auxiliary collections after each operation.
* For empty compaction inspect all four metadata paths. Require the
  owner UUID to remain the same and both state collections to stay
  empty. Require absence of temporary and retired names and check
  zero counters on success.

#### Typed collection and statement identities

The [typed identity histories](mongo80/declared_identity.py) use the
[release BSON declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/basic_types.idl)
and a UUID bound by [listCollections](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/).
Reject 16 generic binary bytes and a UUID-shaped string. Accept the
actual collection UUID with BSON subtype four. For a bulk request the
UUID is part of the namespace entry. Check the collection identity,
ready indexes and all rows after every invalid request.

Both the statement base and each member of a statement vector are
BSON int32. Reject an int64 or double with the same numerical value
and reject a binary replacement for the number or vector. Check
single-statement findAndModify separately from the two-operation
write commands. Verify state and results after the valid int32 control.

Each C history stays on one client. Wait for the checked catalog entry
before sending the request that uses its UUID. The adapter accepts only
the complete registered history for this incremental exchange. Neither
a successful command with item errors nor an early client exception
satisfies the required server command error.

#### Typed catalog changes

The [collMod transitions](mongo80/declared_changes.py) bind one
namespace, read its state and request one malformed field. Require
a positive command error and the original state. Then supply the
valid value in an otherwise identical request and re-read the same
state. Use a fresh namespace for each field and for its C counterpart.

For a secondary index inspect visibility, TTL, unique preparation and
conversion in both directions. A dry run leaves preparation intact.
For collections inspect the validator and its policies, capped count,
image settings, time-series window and expiry. Inspect the mixed-schema
flag through the release catalog expression. For views read distinct
rows from the original and changed source or pipeline and check the
final definition. Each C failure must report the server's error code.

#### Typed release fields in the catalog

The [release catalog cases](mongo80/declared_catalog.py) specify
one-field variations of the published 8.0.38 declarations. For each
path, replace its value with BSON generic binary. Require a positive
command error, a message and no cursor or write errors. Use the same
namespace and endpoint for the well-typed control. Repeat each pair
through the C simple command, checking the monitored BSON and error
code. These paths are counted in the release inventory separately
from the manual's option table cells.

* For creation compare `autoIndexId`, the time-series options object,
  the flag inside the image options and each of the four clustered
  index fields. Require absence before and after rejection, followed
  by creation and the expected catalog metadata. Check clustered
  index metadata on both the collection and index.
* For `createIndexes` compare the command's version, the time-series
  namespace flag and the return-on-start option. Use false as the
  ordinary build control for the two flags. Check that the only index
  immediately after rejection is the primary. The successful control
  must add the requested secondary index.
* For both listings check the cursor object. For `listIndexes` also
  check the two build information flags and the time-series namespace
  flag. Require an exhausted single-batch reply on the valid request
  and verify the underlying catalog separately.

#### Collation grammar and catalog

The [declaration cases](mongo80/collation_catalog.py) apply the
[8.0.38 parser tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/collation/collator_factory_icu_test.cpp)
to the [collection and index contract](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/collation.js#L79-L151).
Check the same histories with raw commands and the monitored simple
database command. These predicates address the pinned release.

* Reject the 37 malformed locale strings with code 2. The four unsupported
  alias and identifier examples require a positive code. Check each
  of the ten wrong field types for code 14. Invalid enumerations and
  the four prohibited strength values require code 2. Missing locale
  requires 40414 and an incompatible version string requires 161.
* Reject an unknown field, backwards primary strength and lower or upper
  priority at strengths one and two without a separate case level.
  Require an error message, an empty filtered catalog and a successful
  create with the same name. Check the new collection's effective values.
  Keep each known field present when correcting a type, using the
  corresponding default for US English.
* Accept US English defaults, explicit options, strengths one through
  five, separate case levels and reversed secondary comparisons. Treat
  int32, int64 and double one as the same strength in stored metadata
  while retaining the input BSON type in the request. Compare the complete
  expanded collation including version `57.1` on the collection, primary
  index and a new secondary index with no collation override.

#### Linguistic comparisons

The [finite keys](mongo80/linguistic.py) use the
[manual fields](https://www.mongodb.com/docs/v8.0/reference/collation/#collation-document)
and [release factory tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/query/collation/collator_factory_icu_test.cpp#L840-L1140).
Apply the selected key to equality, a strict upper bound and sorting.
Break equal keys by increasing integer identifier in either direction.
The [paired histories](mongo80/linguistic_cases.py) check the original
strings, counts and filtered and unfiltered order in find and aggregation.
They repeat each comparison through C collection APIs with monitored
commands and a final read without collation.

* For US English `a`, `A`, `á` and `Á`, strength one omits accents.
  At strengths two and three unaccented letters precede accented letters.
  Compare case at strength three or with `caseLevel` enabled. Within the
  remaining ties, upper case precedes lower for `caseFirst: "upper"`.
  The modes `lower` and `off` put the lower case first in this alphabet.
* With normalization on at strength three, a single composed acute a
  and the corresponding letter plus U+0301 compare equal. Keep both
  spellings in the results.
* For two lowercase a characters at strength two, compare acute marks
  from left to right. With `backwards` enabled start on the right.
* Compare `ab` separately to `a b` and `a-b`. At strengths one and
  three, shifted handling ignores the space. It also ignores the hyphen
  for `maxVariable: "punct"`. Each significant separator precedes the
  following b. Test non-ignorable handling and strengths four and five
  with both variable categories.
* For `de` order `of` before `öf`. For `de@collation=phonebook` the order
  reverses. The selected German domain contains only this pair.

#### Numeric string ordering

The [numeric key model](mongo80/numeric_strings.py) and
[histories](mongo80/collation_runs.py) cover the
[manual restrictions](https://www.mongodb.com/docs/v8.0/reference/collation/#numericordering)
and the release [scalar and array examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/query/sort/sort1.js#L38-L61).
Use an explicit US English comparison. With numeric ordering enabled,
read each contiguous decimal run left to right. Split after each
254 digits and compare the resulting unsigned magnitudes in sequence.
A short run can contain leading zeros. In this domain a long run
must start with a nonzero digit. The supported decimal blocks are
ASCII, Arabic-Indic and fullwidth. Preserve the original spelling.

Compare strings with the same intervening literals, or the manual's
mixture of unsigned runs, hyphen-prefixed strings and period-separated
runs. The hyphen sorts before a leading digit. The shorter of two
equal prefixes sorts first. A sign, period or exponent letter does
not become part of a numeric value. For example, `2.2` precedes
`2.10` and `-2.1` precedes `-10`. For the disabled control limit
comparison to ASCII forms in the fixture and use lexical ordering.
Check explicit binary, string and document substitutes for the Boolean
flag as separate command errors.

Match equality or a strict upper bound on a single field. At least one
member must match in a nonempty flat string array. Count each matching
row once. Sort ascending by the smallest element of the full array
and descending by the largest. All elements remain eligible after
filtering. Resolve ties by the ascending integer identifier. Compare
find and aggregation cursors in both directions, C count operations,
started commands and original rows after the reads.

#### Collated projections

A [terminal projection](mongo80/collated_projections.py) carries the
effective comparison through evaluated branches, local bindings and
array iteration. Resolve operands in the current row and lexical
scope. For English and French words check equality and inequality,
plus relational results on equivalent keys. The projection does not
derive ICU ordering for unequal words. For short canonical unsigned
digit strings in the numeric profile, compare integer magnitudes
when `numericOrdering` is true and binary strings when false.

Apply the same equivalence to [membership and the array search](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/collation_expressions.js#L51-L66).
Search the original array in order, applying the start and exclusive
end before selecting the first match. The byte and code point
substring operators and `$split` still require literal text. For
ASCII digit strings `$strcasecmp` retains lexical ordering.

For [set expressions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/collation_expressions.js#L67-L103),
compute equality, subset, difference, intersection and union on
comparison keys. Require one actual input value per output class.
The comparison does not choose between two eligible spellings.
This covers arrays of scalar words, integers and null only.

[Local expressions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/expressions/collation_expressions.js#L108-L260)
keep the same comparison in `$cond`, `$switch`, `$let`, `$filter`,
`$map`, `$reduce` and `$zip`. Preserve selected input strings and
the order of filtered or mapped values. Require the same projected
rows from the C aggregate cursor. For a collection default, check
that the started command omits the collation. A later explicit
simple comparison must take effect for that operation only.

Observe operation placement in [the driver contract](https://specifications.readthedocs.io/en/latest/collation/collation/).
Require a comparison document on the corresponding individual statement
for updates and deletes. Find, findAndModify and aggregate receive it
on the command, including count_documents implemented with a pipeline.
For durable profiles repeat an inherited read, catalog inspection and
unique insertion attempt across a flush and reopen.

## Acknowledgment and response ordering

The [write-concern histories](mongo80/concerns.py) distinguish a sent
operation from an acknowledged operation. For a [request with moreToCome](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/message/OP_MSG.md#L124-L132)
use `w: 0` and omit journaling or set it to false. Apply the abstract
write, including ordered failure effects, with no reply predicate.
Continue on the same connection. The next acknowledged command must
receive the next response with its own request ID and the predicted rows.
Until that check succeeds, the runner credits none of the pending sends.
A history cannot end or change connections with a silent write pending.

An unacknowledged C call can succeed locally without server counts or
per-item errors. Require absence of a session identifier. The
[driver options](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/read-write-concern/read-write-concern.md#L284-L304)
reject journaling with zero acknowledgments before sending a command.
The raw command combination is outside this slice.

### Command admission with an explicit write concern

For each command C and its otherwise valid arguments A, the
[admission cases](mongo80/concern_options.py) keep the absence of
`writeConcern` distinct from an empty document. Denote by S the
documents, index definitions and output catalog observed just before
the command. The following checks take place outside transactions.

| Case | Required reply | Observation after the command |
|---|---|---|
| [Read-only operations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/commands_that_do_not_write_do_not_accept_wc.js#L14-L60) with `w` equal to one or the unknown mode `invalid` | Command error 72, no write concern or per-item error | Removing the concern permits the same find, distinct, count or inline mapReduce. The input still equals S. |
| [Router ping](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/validate_commands_wc.js#L11-L24) with `{}` or `{w: 1}` | The same command error | The ping succeeds without the field. Each concern permits insert and delete, with counts and both batch contents verified. |
| [Standalone writes](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/commands_that_write_accept_wc_standalone.js#L148-L179) with an unknown mode, `w: 2` or a string journal flag | Command error before applying C, with an integer code and a nonempty message | Read S again after **each** failure. A failed index creation leaves the index list intact. Neither output operation creates its destination. |
| Same write with `w: 1, j: true` | The normal acknowledged reply and no write concern error | Apply the independent transition for C exactly once and inspect the result, including the original input for a collection-writing operation. |

The standalone cases exercise insert, index creation, pipeline update,
both field and pipeline findAndModify, removal, one applyOps insert,
aggregation with `$out` and mapReduce with replacement output.
The release tests give the standalone rejection phase and leave
the exact code open. These cases check visible state while the server
is running. Durability through process recovery is checked separately.

On an initialized primary the [replica examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/commands_that_write_accept_wc.js#L169-L196)
check the same final state after a majority acknowledgment and a
request naming an unknown mode. In the [replica programs](mongo80/named_concerns.py)
replace the applyOps insert by replacement of a known identifier.
Start each case in its own namespace. Require the ordinary operation
result in both cases. Only the unknown mode adds
[`writeConcernError` with code 79](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/libs/tags.js#L216-L223).
Check the name, message, client-supplied mode and absence of a timeout
flag. An unknown mode cannot be satisfied by waiting. In particular,
check the new index, completed output and unchanged input after that
acknowledgment error. The single-voter profile covers mode lookup and
the resulting local state. Replication is checked separately.

The [router programs](mongo80/routed_concerns.py) use two owners and
the [published operation table](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/commands_that_write_accept_wc_shards.js#L515-L559).
Run each shape once with majority and once with an unknown mode.
Check the partition map and both members before exercising a split
collection. For index builds, read the resulting key patterns on
each owner as well as through the router. A rename within the same
database returns success even with the unknown mode. Check both
namespaces and the destination index.

An acknowledged insert spanning two owners can return a
[combined concern error](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/read-write-concern/read-write-concern.md#L577-L580).
With the unknown mode require code 64 and one error per owner,
in either order. Identify code 79 by its number or the [release
name](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/base/error_codes.yml#L129)
in each stringified error. An update on one owner retains
code 79. Require both inserts and the update to be visible. Check
the supplied mode and its provenance if included. The [release schema](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/rpc/write_concern_error.idl#L37-L48)
permits omission of `errInfo`. Check the manuals' stronger
`errInfo.writeConcern` requirement separately under `rmode.details`.

An unknown mode on a routed output operation produces a command
error. Start the replacement cases with no destination rows and
require that the destination still reads empty. For map-reduce
merges send all emitted keys to one owner of the destination.
Require the complete sums there and an unchanged sentinel on the
other owner. Cover same-database and cross-database destinations.
Read the input again in every case. A decoded write reply that
violates a predicate still permits these fixed postcondition reads.
The [inventory check](../../../tests/mongodb/contract/mode_tables.py)
links both concerns to each of eight direct and 18 routed cases.

For the larger command set, the [release test table](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/write_concern_all_commands.js#L84-L3018)
classifies commands that do not accept write concern. In a selected
state S that permits a command, add `{w: 1}` as its only extra
option. Apply the command-level rejection predicate from the
published find and ping tests. The error code for each additional
command is a prediction to be checked. Removing that option must allow
the original transition from S. Preserve the connection, cursor,
session, namespace and other arguments. State checks cover only the
observations that follow. For example, rejecting a getMore must leave
the next batch available and rejecting an unlock must leave the
original lock releasable.

For the [majority cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/write_concern_all_commands.js#L5718-L5737),
use a healthy majority and an eight-second timeout. Inspect the
oplog note, the database's current primary before and after a request
to move to that shard, the ordered shard key before and after refinement
and the recorded migration restriction. Passing the string `"false"`
instead of a Boolean must fail without changing that restriction.
Record the restriction as false while disabled and require the field
to disappear on re-enabling. The live index test changes the required
build quorum while two of three voters are online. Its write concern
and its index readiness threshold have separate meanings. These
successes cannot establish how a sharded command handles a timeout
or whether it upgrades a weaker requested concern.

The [cardinality parameter](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/cluster_cardinality_parameter_basic.js#L10-L41)
distinguishes two fresh deployments. Read `hasTwoOrMoreShards` on
the config member in each and on the ordinary member when present.
While the flag is false, apply the [movement restriction](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/cluster_cardinality_parameter_interrupt.js#L67-L100)
even for the current primary. With the flag true, require the
[successful no-op](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/move_primary_basic.js#L63-L69)
on each shard. Keep the config destination and database constant in
both deployments, omit the concern and then supply the explicit one.
Require unchanged assignment after each call. This does not describe
the flag after a shard removal or simulate an interrupted addition.

## Persistent profile

A journal-acknowledged write with `w: 1, j: true` or a successful unlocked
`fsync` establishes a durability boundary. Any subsequent ordinary write
clears the model's guarantee until another such boundary. A recovery
transition requires a boundary and no live cursors. The controller
interrupts only its owned child process and reopens the same private
store. Document state persists and connection-local bindings expire.
The next read must return the pre-interruption rows. The validator
also checks hand-written histories for a successful boundary immediately
before interruption. The two process-setting reset schedules and the
unflushed oplog capacity question make no claim of durable data and
have separate rules. This checks process
recovery. Host power loss and replica rollback have separate requirements.

## GridFS

The [bucket model](mongo80/gridfs.py) consumes the seven
[driver upload examples](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/tests/upload.json).
For a file of length `L` and positive chunk size `S`, use
`ceil(L / S)` chunks. Chunk `n` has parent `files_id` and generic
BSON binary bytes from offset `n * S` up to the lesser of `L` and
`(n + 1) * S`, excluding that endpoint. An empty file has no chunks.
Store the length as int64 and the upload date as a BSON datetime.
Create the [two bucket indexes](https://www.mongodb.com/docs/v8.0/core/gridfs/#gridfs-indexes)
and write file metadata after the chunk records.

The explicit [deprecated file command](https://www.mongodb.com/docs/v8.0/reference/command/filemd5/)
receives an ObjectId and a bucket name. Use the GridFS `md5` string
and the driver's published legacy checksum for this interpretation of
the result. The command page describes the value without listing every
reply field. Use two buckets with reused file identities and different
bytes, insert the chunks in reverse order and verify the ascending
read. Request journal acknowledgment for each inserted batch in the
recovery schedule. Repeat the reads after reopening. The ordinary upload API must
never issue this command.

The [C stream model](mongo80/grid_client.py) keeps one bucket and
one open stream per actor. On its first write, check the file probe
and creation of both indexes. For every file, [libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-bucket-file.c#L319-L368)
inserts each complete chunk during writes. Closing the stream saves the
tail and file metadata. A successful close is idempotent. Observe a
fresh lookup, and read back in separate calls that can split a chunk
or cross a chunk boundary. Require the actual byte count, bytes and
zero at EOF. An empty file produces no chunk query.

The [abort and deletion rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L564-L579)
require abort to remove uploaded chunks and reject further writes.
Verify that the identity is free to use again. On deletion of an
existing file, remove the file before its chunks. Check both collections
for absence and require a missing-file error on a repeated deletion
or download. Verify explicit equality on all driver ID queries.

For [damaged files](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/tests/download.json#L347-L522),
first upload and read back the whole valid file. Then remove an
intermediate or final chunk, or change its length. Apply both changes
to the intermediate and final lengths in order before opening the
download. A read across the defect returns minus one without bytes.
The stream reports a missing chunk for a gap or a corruption error
for an incorrect length. The test covers detection at the driver API.

### Legacy GridFS file handles

The [file model](mongo80/grid_files.py) uses the seven upload inputs
on private buckets with one unrelated file. Require both borrowed
collection names, the chosen or default chunk size, an initial
ObjectId and the time of creation. Retain that date across saves
and a later metadata edit. Check string, array and document setters
through their getters before and after reopening. Treat the supplied
checksum as an opaque legacy file attribute. Use a string id, explicit
ObjectIds and an id generated by the driver.

The [2.6.1 write path](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file.c#L500-L572)
accepts one or two byte buffers. A write that crosses the four-byte
page boundary flushes the first page and the dirty metadata. Require
the intermediate length of four. The final page remains buffered.
[Saving a dirty page](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file.c#L664-L700)
issues a replacement upsert for the chunk, then calls save on the
file with its page cleared. Both that nested call and the outer
save upsert metadata. An empty file or metadata-only change has a
single update. A clean save sends no command. Check each selector,
update, binary payload and integer width. Reject an immediate attempt
to replace the id of a clean saved file. Scan both collections to
check the final state independently of the callbacks.

The [legacy stream constructor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs.c#L245-L292)
reads a private file stream to EOF and consumes its descriptor. Check
the descriptor without dereferencing the released stream. The new
file starts at offset zero. On a fresh lookup by filename check
all three seek origins, preservation of the offset on a negative
seek, full readback and EOF. After deleting by id require a clean
miss and only the control file and chunk.

Exercise the [file list](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file-list.c#L74-L127)
separately. Check lazy execution, ascending revisions and clean
exhaustion. A record with zero chunk size must report corruption.
For removal by filename exercise one match and an empty selection
through the public wrapper. In the three-revision case verify the
projected ids, issue both canonical unordered delete commands with
the ids from the seed, check both counts and repeat with no matches.
Finally drop both collections and check the absence of each name.
Concurrent modification remains open.

The [private removal peer](mongo80/grid_removal.py) checks the
[public wrapper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs.c#L329-L416)
with zero, one and three projected ids. Both delete sequences and
both command events must use [canonical BSON arrays](https://bsonspec.org/spec.html)
with every id in projection order. In particular the three keys
must be `0`, `1`, `2`. The pinned C loop formats the index without
incrementing it. Reject repeated keys at the BSON boundary.
Neither the peer nor the callback decoder repairs the array. The
separate direct commands establish only the server's data effects.

In a separate private 2.6.1 program require exactly the same
three projected revisions, API inputs and peer replies. Under
each `$in` in the two delete sequences and two started events,
the [release loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs.c#L378-L404)
predicts three ObjectIds in projection order under the strings
`0`, `0`, `0`. The [private observer](../../../tests/mongodb/contract/grid_indices.py)
represents this invalid array as three ordered pairs. A canonical
array, a missing command, another index, a different file id or
an out-of-order event fails that prediction. The program can only
use its registered loopback peer. No invalid array is re-encoded
or sent to a database. An observer pass supplies no credit for
the ordinary BSON requirement.

### Random access to a saved GridFS file

The [edit model](mongo80/grid_edits.py) starts with five or eight
bytes in four-byte chunks. Reopen a clean handle for each edit.
For original bytes `B`, offset `p` and bytes `W` require
`B[:p].ljust(p, b"\0") + W + B[p + len(W):]`. The returned byte
count is `len(W)`, the new position is `p + len(W)` and the length
is the larger of that position and the old length. A seek beyond EOF
followed by a read alone returns zero and preserves the old length.
Check both exact boundary and partial-page gaps against the
[driver write tests](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-gridfs.c#L877-L923).

Start with the page containing the lesser of the offset and the
original length. Use the sorted chunk cursor if that page exists.
Check each full page written before the last modified one. A gap
marks metadata dirty once its zeros have been filled. The next
page flush also saves the current length. Explicit save handles
the last modified page, which may precede the end of the file.
Require [stable chunk identifiers](https://www.mongodb.com/docs/v8.0/reference/command/update/#update-with-a-replacement-document)
for replacements and fresh identifiers for all additions. Read
the entire file again through a new handle. Check the original
upload date, explicitly supplied checksum field and metadata.

### Streams on open GridFS files

The [stream model](mongo80/grid_streams.py) uses three and five bytes
with four-byte chunks. The [GridFS stream](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_stream_gridfs_new.rst#L11-L28)
borrows the file. An optional [buffered wrapper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-buffered.c#L59-L100)
owns the inner stream and starts with a two-byte buffer. Require
the same base handle in both variants. Check for an open stream,
no timeout or retry, and an unsupported [poll](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream.c#L330-L379)
with return value `-1` and `EINVAL`.

Write the first byte and the rest in one vector. Check the page
boundary, position and dirty save on destruction. Exercise the
failure cleanup function directly as a second way to release the
stream. This does not inject a network fault. Require the original
file id and position to remain readable and a further save to issue
no writes. Check all stored rows, then read the bytes into two new
buffers split after the second byte. Check both buffers, the final
position and release of a clean stream without additional writes.

Two pairs of private peer cases isolate a source conflict. The public
[flush](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_stream_flush.rst#L11-L26)
and [close](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_stream_close.rst#L11-L24)
contracts require zero on success. The [GridFS callbacks](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-gridfs.c#L70-L98)
return the Boolean file save result directly. Load a clean saved
file and require zero on the public program and integer one on the
2.6.1 program. The adapter exposes the raw status and an independent
Boolean indicating whether that integer is zero. On both paths check
the file identifier after releasing
the stream. These programs supply only driver evidence.

The `grid-saves` deployment cases check the same integer convention for
both direct and buffered streams. Inspect the caller-owned file and
the persisted collections independently. Use 4-byte chunks.

* Save five bytes across two pages, inspect every row, reopen the
  file and repeat the operation on the clean handle. Require no new
  writes on the clean call. The public contract requires zero on both
  calls. The pinned callback returns one.
* Set a private validator to reject the first page of a three-byte
  file. A failed [page update](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file.c#L664-L700)
  leaves the page dirty. Destruction must retry just that update. No
  page or metadata for this id may survive.
* Instead reject the metadata after the page is written. The
  [metadata save](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file.c#L185-L196)
  clears the dirty flag, so destruction issues no update. The page
  must remain without a matching file record.

In both rejection cases require server error 121 through the file
error accessor, then the same file id after destroying the stream.
The public failure convention is −1 with `errno` set. The pinned
callback returns zero. Record the raw integer and whether `errno`
was set on the call. Verify the control file and the number of
unlinked pages before and after explicit application cleanup.

### Transfers on caller streams

The [whole-file model](mongo80/grid_copy.py) applies the
[GridFS transfer rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L491-L634)
to the [C copy operations](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-bucket.c#L242-L329).
Use one private bucket per file. Generate byte `i` as `i mod 256`.
The adapter selects only temporary files and private pipe ends. It
accepts no external path or numeric descriptor.

| Bytes | Chunk bytes | Identifier | Boundary |
| --- | --- | --- | --- |
| 0 | 8 | Generated | No chunks or download query against the chunks collection |
| 1 | 2 | Supplied | One partial chunk |
| 1,024 | 256 | Supplied | Exactly four chunks |
| 1,051 | 257 | Generated | Four full chunks and 23 trailing bytes |
| 513 | 128 | Supplied | One byte beyond a source read and four chunks |

Require the file and every chunk to share the chosen parent. A generated
identifier binds at the first insert that uses it and must also equal
the public return value. Require the upload date and distinct chunk
identities to survive a scan of both collections. Check the original
descriptor before and after each transfer, including errors. On successful
upload a further read must return EOF. For regular file destinations
require a successful flush and the original descriptor still open.
Check the full contents and length after the caller closes and releases
the stream.

The last case first attempts to download an absent file, then supplies
an unreadable stream. Require an abort scoped to that file and verify
both collections are empty before retrying the upload. Supply an
unwritable destination and check that another download succeeds. These
faults precede the first successful byte.

### Partial transfers on caller streams

The [partial transfer model](mongo80/grid_partial.py) supplies the
[C stream callbacks](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream.h#L34-L51)
with bounded arrays. No callback contacts a server. Track the bytes
accepted, error, positive short write, close and destroy independently.
Encode byte `i` as `(i + floor(i / 256)) mod 256` to distinguish blocks.

For a 1,025-byte upload with 128-byte chunks, let the source deliver
`p` bytes and then fail. Exercise `p` in 1, 128, 129, 513 and 1,025.
Require `floor(p / 128)` inserts and one delete for that file id.
Preserve an unrelated file and its chunks. The metadata and chunks
for the failed upload must be absent. Reuse the id and check all bytes
after retry. This [abort obligation](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L556-L579)
applies to a source read error. A server write failure has a separate
rule prohibiting cleanup of orphaned chunks.

On download, accept 256, 512 or 1,024 bytes and fail the next write.
Require a stream error, the exact prefix, no implicit close or destruction,
and a successful read through a fresh handle. A separate private peer
supplies intact files and tests a positive [short write](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_stream_write.rst#L29-L34)
on the first call. The destination accepts all subsequent writes.
The [full contents requirement](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_gridfs_bucket_download_to_stream.rst#L25-L38)
remains mandatory because the [download loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-bucket.c#L428-L461)
checks only for a negative count. With first acceptance `k`, a separate
2.6.1 program requires exactly the first `k` bytes followed by any data
starting at offset 256. Check bytes and counts for lengths 5, 257 and
513. A successful API status alone supplies no evidence of a full copy.

#### Successful short writes on a stored file

The `grid-blocks` cases pair every bounded short write with a full
destination on a fresh bucket. Vary file length from 5 through 1,025
bytes and storage chunk size from 97 through 511. Exercise a short
first, interior or final write. Let `D` be the input, `p` the accepted
length before that write, and `k` its positive return value. All
subsequent calls can accept everything. Capture the actual offset and
offered length inside the callback. A missing call cannot pass.

* Under the public requirement, a successful call delivers all of
  `D` in order and leaves the destination open and caller-owned.
* In 2.6.1 the [reader](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-bucket-file.c#L372-L419)
  fills a requested block across storage chunks. The copy loop offers
  `min(256, len(D) − p)` bytes. If the destination accepts fewer, the
  next read starts at `p + 256` or EOF. Require exactly
  `D[:p+k] + D[p+256:]` on this release. For full writes require `D`.
* Check both predicates against the same callback observations. Verify
  two monitored finds, file metadata and the complete contents of a
  separate read. This distinguishes a missing interval at the caller
  from a change to stored data.

### Rejected GridFS inserts

The [upload failure model](mongo80/grid_rejection.py) distinguishes a
[server rejection from a caller abort](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L556-L579).
Create a control file first. Install a strict error validator that
rejects a chosen chunk number or the new filename. Use a known file ID,
128-byte chunks and no validation bypass.

For a file of length `L`, let `N = ceil(L / 128)`. With a failed chunk
`k`, only ordinals `0 .. k-1` remain. With a failed file record, all
`N` chunks remain. Require no more inserts and no implicit deletes.
Require error 121 and no readable file for the rejected ID.

- A full chunk fails during the write, which returns minus one. The
  final partial chunk and file record are attempted on close. The
  [upload close callback](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-stream-gridfs-upload.c#L56-L69)
  returns one after failure. The public stream error must persist on
  inspection after close and after another rejected write. Destroying
  the stream must send no new command.
- A whole-file copy that fails at close returns false with the original
  server error. The caller still owns an open source at EOF.
- Read the chunks by file ID in ordinal order. Match the data and
  generated ObjectIds from the insert callbacks. Restore the validator,
  then explicitly remove the orphans and check the exact count. Require
  a successful upload and download with the same ID. Independently
  read the control file before and after cleanup.

The [C copy loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-bucket.c#L267-L293)
calls abort on a failed full-chunk write. A private peer rejects the
first, second or fourth full chunk, then treats any further command as
a violation. For the same three failures the 2.6.1 peer requires exactly
one delete scoped to that file's chunks and the original server error.
An independent control rejects the one-byte tail during close.
Correlate the generated IDs in the document sequences and callbacks.
These programs carry only client evidence.

In the `grid-abort` deployment cases, use a real caller file and
reject one numbered chunk in a collection validator. The 2.6.1 helper
reads 512 bytes at a time into 128-byte chunks. A failed full chunk
`n` consumes through byte offset `min(length, 512 × (1 + floor(n/4)))`,
exclusive. Require the next byte or EOF from the caller's still-open
descriptor. A final partial chunk fails at close, after EOF.

Check the command stream and persisted state separately.

* The [GridFS rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L556-L572)
  requires the failed insert to end the command sequence. The stored
  chunks must be exactly the acknowledged prefix until application
  cleanup.
* For a full chunk, the pinned driver instead sends one file-scoped
  delete after the insert and must leave no chunks. For a partial
  chunk at close require no delete and retain every preceding id and
  byte. Preserve error 121 in both paths. When the first insert fails,
  both state predictions are empty. The operation sequence still
  distinguishes them.

Only after both observations may the caller remove surviving chunks.
Check the exact count, retry the same id successfully and read the
unrelated control file on either side of cleanup.

### Metadata retries and file revisions

The [download model](mongo80/grid_retries.py) covers the pinned
[download cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_reads/unified/gridfs-download.json)
and the series with eleven [retryable error codes](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/retryable-reads.md#L40-L58).
Seed the file and chunk collections on the selected deployment. A private
relay may close the first connection or answer the first metadata find
with a specified error. With retries enabled, one eligible failure leads
to a second identical metadata query. A second failure or a failure with
retries disabled ends the download without reading chunks. Require the
socket error or server code, the exact number of faults applied and the
complete ordered list of started events. A successful download returns
the stored byte followed by end of file.

The ID path uses the C bucket and stream APIs. The [pinned runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L52-L55)
skips the optional by-name helper. Exercise the equivalent lookup on
the public GridFS file handle with `mongoc_gridfs_find_one_with_opts`,
check the selected id, then read with `mongoc_gridfs_file_readv`.
This C composition is partial evidence for a by-name operation.
The [public helper programs](mongo80/driver_helpers.py) use
the [single-call API](https://github.com/mongodb/mongo-python-driver/blob/4.20.3/gridfs/synchronous/grid_file.py#L976-L1024)
for each published by-name result or error. Require the exact returned
bytes on success. For a terminal failure check the error and require
an empty destination. Capture every started command in the operation
window, including the metadata query and any retry. A chunk read is
allowed only after a successful metadata lookup.

For the four disabled cases create a second client, database and
bucket after the default entities. Check each client's retry setting.
Use the designated client for installation, the download and cleanup.
Check the exact number of server entries. The primary C programs
retain the independent event and installation obligations. See the
[driver helper suite](README.md#driver-helpers).

Four additional schedules use three files with the same name inserted
out of date order. For [revision](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L825-L831)
`r >= 0` sort by upload time ascending and skip `r`. For `r < 0` sort
descending and skip `-r - 1`. Select one file. Exercise 0, 1, -1 and -2.

### Generated GridFS identifiers

The [runner bucket examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/unified/poc-gridfs.json)
start with one ten-byte file in three chunks. A failed file lookup
ends before reading a chunk. Deleting chunk one still permits a
successful file lookup, followed by a failed read with no bytes
and a missing-chunk error from the stream. A successful bucket delete
leaves both collections empty.

The [upload history](mongo80/runner_grid.py) binds the generated
ObjectId at stream creation. Check the first four bytes on write,
the last byte on close, and the file record after the last chunk.
Read back the latest record and the two chunks in sequence. Reuse
the stream's file ID throughout and the record's upload timestamp
on readback. The published case permits a legacy checksum. The
current GridFS upload rule requires this field to be absent.

### Literal GridFS identifiers

The [GridFS query rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L382-L396)
require an explicit `$eq` around the entire supplied id. A document
containing an operator name and a BSON MinKey value is still a single
identifier. The [published cases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/gridfs/unified/queries-use-eq.json)
seed two files and one chunk with integer lengths, an epoch timestamp
and private bucket names. Check the exact requested bytes on download.
For deletion, remove at most one file and then all matching chunks.
On a miss, stop after the files collection request with the C GridFS
missing-file error. Read both collections after every operation.

The [C test runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L57-L59)
skips both rename examples. The [model](mongo80/grid_ids.py) checks
the specified single-document update, its counts and stored outcomes
with `mongoc_collection_update_one`. The [driver helper suite](README.md#driver-helpers)
also calls bucket rename. Require success for the known ID and a
missing-file exception for the literal document ID. Observe exactly
one equality update in each window and read both collections.

## Inspecting a clean collection

The [inspection model](mongo80/inspection.py) exercises
[`validate`](https://www.mongodb.com/docs/v8.0/reference/command/validate/)
on new private collections with three readable documents and two
indexes. Bind the UUID from the catalog, then check the name, UUID,
validity and counts. No errors or repairs are expected on these
inputs. Require zero unreadable and zero noncompliant documents.
Under full validation, count three index entries for each index even
though the secondary key has just two distinct values. Both index
details must indicate validity.

Run metadata validation separately from every enabled scan option.
Require a valid result without assuming a document scan. Reject
combining metadata with another enabled option, repair with explicit
BSON conformance, and repair on a replica member. Run the background
case after a successful flush on a quiescent database. On a
[replica member](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/background_validation.js#L10-L26)
require a clean scan. For the standalone the
[release validation hook](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/hooks/run_validate_collections_background.js#L24-L31)
allows `CommandNotSupported`. Only that failure with code 115
or a clean scan with the correct identity is admissible on our
quiescent ordinary collection. Recheck its UUID after the call.
Also score the manual's unqualified success reading separately. Require every
original document and both indexes after each raw schedule. Send
metadata and full requests separately through the C command helper.

This bounded domain does not test recovery of damaged BSON, repair
of missing or extra entries, concurrent writes during background
validation, checkpoint selection, secondary locking or mixed-schema
time series records. A clean repair request cannot close those gaps.

## Namespace moves

The [rename histories](mongo80/renames.py) send
[`renameCollection`](https://www.mongodb.com/docs/v8.0/reference/command/renameCollection/)
on admin with qualified names, explicit write concern and a comment.
Check both filtered catalog entries after every attempted move.

* A same-database move changes only the namespace. Bind the original
  [collection UUID](https://www.mongodb.com/docs/v8.0/reference/command/listCollections/)
  and require it, the documents and the secondary index under the
  target name. When that name is occupied, omission and false both
  reject replacement. Both sets of documents and both distinct
  identities survive those failures. True replaces the old target.
* A process restart after a successful flush may carry the original
  UUID across that boundary in the designated replacement history.
  A live source cursor in a separate history cannot continue on
  the old name after a successful rename.
* A cross-database move copies the documents and removes the old
  name. Leave its UUID relationship unspecified. Reject non-admin
  execution, a time series move and either direction between local
  and a replicated database in the one-member replica profile.

The [C helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L2120-L2188)
rejects a dollar sign in the target name before sending a command.
Check the original name on local and remote rejection. After success,
inspect the new name and read through that same handle. Require the
find on the target database. A false replacement flag is omitted from
the monitored rename. Replication effects, interrupting active builds,
concurrent readers and comment visibility in logs need separate checks.

## Engine configuration declarations

For [index defaults](mongo80/catalog_names.py), compare a string
directly under `wiredTiger` with an options document containing
that string under `configString`. Require rejection followed by an
empty catalog result for the string and require the repaired setting
in the collection options. This test checks the
[document structure](https://www.mongodb.com/docs/v8.0/reference/command/create/#specify-storage-engine-options)
independently of compression behavior.

The [engine option model](mongo80/engine_options.py) covers the
[documented compressor example](https://www.mongodb.com/docs/v8.0/reference/method/db.createCollection/)
on the public request and catalog interfaces. Preserve the submitted
document in collection options, nested index defaults and an explicit
per-index declaration. Repeating the same creation leaves a stored
document intact. Verify visibility after a flush and restart. Reject a
scalar in place of the engine document or the default storageEngine
document. For invalid nested defaults, read an empty catalog,
then create the same collection using the documented compressor and
verify the stored option. A failed index build must leave exactly the identifier index.
Under [strict Stable API V1](https://www.mongodb.com/docs/v8.0/reference/command/create/)
either collection option fails before the namespace becomes visible.

Extract the [C capped collection arguments](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-database.c#L462-L508)
and the [per-index options](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-collection.c#L1606-L1642).
The latter test requires WiredTiger. The portable API checks use
its inputs in an isolated collection. They confer no credit for
the native test on a different engine. Physical compression,
inheritance of native settings, arbitrary engine configurations
and their replication remain open.

## Wildcard index projections

The [projection model](mongo80/wildcards.py) covers ascending or
descending wildcard terms with named definitions on an ordinary
collection. A projection needs the all-fields wildcard. Choose
inclusion or exclusion from the non-identifier paths, with the
documented exception for `_id`. Never admit unique or TTL properties.
Treat two all-fields definitions with disjoint inclusion paths as
different signatures. Repeat, enumerate and remove them independently.

The compound cases apply to **new builds on 8.0.18 and later**.
The [versioned restrictions](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/reference/restrictions/)
require one wildcard term, a nonempty supplied projection, no
inclusion of a regular key, and exclusion of every regular key in
exclusion mode. Regular keys in this domain are top-level scalars.
An identifier-only exclusion requires an identifier key. The cases
leave preexisting definitions on upgrade open.

Extract the [product data and selectors](https://www.mongodb.com/docs/v8.0/core/indexes/index-types/index-wildcard/create-wildcard-index-multiple-fields/).
Add deterministic identifiers. Require hinted scalar and nested
lookups on covered paths. Outside the projection require the ordinary
query result. Dropping the index invalidates the named hint. Check
the projection after a flush and process restart. This verifies
results and hint acceptance, without inferring a physical access plan.

The [listIndexes rule](https://www.mongodb.com/docs/v8.0/reference/command/listIndexes/)
requires the submitted projection form in 8.0. This explicit version
rule governs over the older normalized output illustration in the
signature example. Check field order and BSON types. The typed
C create helper sends two index models in one call, then the list
helper must return the complete catalog including both projections.

## Clustered collections

The [clustered model](mongo80/clustered.py) tracks absence or one
ascending unique identifier definition, an optional secondary index
and a finite map from identifiers to documents. This domain covers
integer or BSON date identifiers within one collection. The
[8.0 manual](https://www.mongodb.com/docs/v8.0/core/clustered-collections/)
defines creation, identifier order, uniqueness and limitations.

* Reject other keys, false or missing uniqueness, a missing key
  and the capped combination. A failed creation leaves the filtered
  catalog empty. Match the supplied name across the catalog and
  index list or bind the generated name in the catalog and require
  it in the index list. Require a single clustered unique identifier
  index. Hiding or dropping that index fails. Create, list and remove
  a secondary index without losing the original.
* The [index count fields](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/)
  describe the number of indexes. The
  [collection statistics](https://www.mongodb.com/docs/v8.0/reference/command/collStats/)
  explicitly count at least the identifier index. The C suite lists
  that logical index. The [8.0.38 index tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/index_signature.js#L42-L61)
  exclude it from the number of separately built indexes. Require
  zero to one on the first build, then one to one on repetition.
  Count the clustered key in both the listing and statistics.
  Also score the prediction of logical counts in the build reply.
  A separate history checks the catalog and statistics across the
  change independent of the build counter question.
* The ordered insert transition accepts the prefix before a duplicate
  key, reports that index and leaves the old value untouched. In a
  second history interrupt the standalone process after a journaled
  write. Reopen the same store and repeat the metadata, uniqueness
  and read checks.
* For the published orders extract the three dates, quantities and
  prices and the strict lower bound. Require the sole order after
  the cutoff. Explicit sorts on distinct identifiers check order.
  Forward and reverse collection scans check full content because
  the [natural order caveat](https://www.mongodb.com/docs/v8.0/reference/method/cursor.sort/#return-in-natural-order)
  limits any guarantee from unsorted output. These checks cannot
  establish physical storage layout or cost.

Extract all three [C driver examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/collection-management/clustered-indexes.json).
Use isolated namespaces, create the initial empty collection and
apply the declared drop and create operations. Check command-started
events and the typed results of the existence, catalog and index
helpers. The expected version must be a BSON integer. The examples
leave the specific number unspecified.

## Time series collections

[Single-setting controls](mongo80/catalog_names.py) distinguish
the name of one top-level field from a comparison across fields.
The [release tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/timeseries/timeseries_create.js#L178-L185)
require error 72 for a dotted time or metadata name and for a
metadata name equal to the time name. The
[metadata restriction](https://www.mongodb.com/docs/v8.0/reference/command/create/#time-series-options)
also excludes `_id`. After each failed create, list both the
logical name and its `system.buckets.` name and require no entries.
Repair the field, create the series and read the stored options.

The [measurement model](mongo80/measurements.py) tracks a declaration
and a sequence of documents. It preserves multiplicity, including
measurements with the same public identifier. Only a successful
[creation](https://www.mongodb.com/docs/v8.0/reference/command/create/)
installs the declaration. The public catalog must list type
`timeseries` and the supplied fields. For a declared metadata field
require a [compound index](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-index/)
on metadata followed by time. Require no automatic `_id` index.

| Input | Obligation |
|---|---|
| Time field | A field name is required. Every accepted measurement has a BSON date there. |
| Optional metadata field | Must differ from the time field and `_id`. A measurement can omit metadata. |
| Granularity | Seconds by default. Seconds, minutes and hours correspond to maximum bucket spans of one hour, one day and 30 days. |
| Custom span and rounding | Supply both with the same integer in 1 through 31,536,000. Omit granularity. |
| Invalid declaration or capped option | Reject creation and verify absence by name. |
| Invalid measurement | Report the original item index. Stop on the first ordered error and continue after unordered errors. |
| Successful journaled measurements | Require all rows, declaration and index after a process interruption. Accept another measurement with the same identifier. |

The [C driver examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/collection-management/timeseries-collection.json)
are extracted with their requests and sorted results checked against
the command events. Give each example a separate collection in the
test database. Materialize the initial empty collection and use
`mongoc_database_has_collection` for the existence assertion.
Preserve expiration, timestamp values, sort order and identifier
multiplicity. Only the isolated historical measurements profile
[disables the TTL worker](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.ttlMonitorEnabled).
This prevents the old dates in a seven-day collection from expiring
during the check. Never use that profile for production.

The [mutation model](mongo80/series_changes.py) lengthens named and
custom bucket spans with dedicated
[`collMod` requests](https://www.mongodb.com/docs/v8.0/reference/command/collMod/).
Reject a decrease or a mixed change and read back the prior options.
Set, change and disable expiration without asserting timing of deletion.
For [metadata updates](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-limitations/),
use a metadata predicate, a modifier affecting metadata only, multi
mode and no upsert. After an invalid update require an error and
unchanged documents. Check the distinction between matched and modified
counts. Delete one by time and many by metadata. The typed C client
also checks surviving rows in timestamp order.

The observations cover the public API. Physical bucket layout,
compression, precise removal timing, cross-shard movement, extra index types
and concurrent writes require separate obligations.

### Routing time series data

The [router model](mongo80/series_routing.py) uses one config shard.
For a new collection pass all three time series fields with a ranged
metadata subfield to
[`shardCollection`](https://www.mongodb.com/docs/v8.0/reference/command/shardCollection/).
For a populated collection create a hashed index on a metadata
subfield and omit the time series fields. Check the public declaration,
the shard key index and the default compound index. Use timestamps to
read both measurements sharing one public identifier. The C driver also
issues the new collection sequence through the router.

For [custom buckets](mongo80/shard_fields.py), begin with equal one-hour
limits. Set each limit separately to zero or to one second over a year.
These also make the limits unequal. Require rejection and an empty
catalog after each attempt, then create with the original pair, check
the indexes and read back both measurements.

Reject a missing supporting index on a populated collection. Reject
the identifier, an ordinary reading, hashed time and time before
another key. Time as the final ranged key is deprecated in 8.0.
These checks establish only the creation and routing surface on this
deployment. The observations cannot prove distribution across shards.

### Measurement cursor names

The public name identifies a writable view. The
[8.0 catalog example](https://www.mongodb.com/docs/v8.0/reference/method/db.getCollectionInfos/)
pairs `weather` with `system.buckets.weather`. The
[driver cursor specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/find_getmore_killcursors_commands/find_getmore_killcursors_commands.md#L241-L281)
permits a returned namespace different from the request. For a
measurement read of collection C in database D the allowed set is
exactly {D.C, D.system.buckets.C}. This bounded domain applies to
standalone and routed queries. It makes no prediction about the
choice for a particular topology. Catalog and index results keep
their separate namespace rules.

Insert three measurements in time order 3, 1, 2 with one shared
identifier. Request ascending time and a batch size of two. Bind
the live handle and one allowed namespace with rows 1 and 2. As in
[libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.c#L1460-L1486),
strip only the database and first dot for the continuation collection.
Use the same handle and require the original returned namespace, row
3 and an exhausted id. These obligations exclude arbitrary aliases,
cross-database substitution and a switch between the two names.

The standalone and router schedules also use the typed C
`mongoc_collection_find_with_opts` API. Within the
[succeeded callback](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_apm_command_succeeded_get_reply.rst#L11-L25)
read each cursor id, namespace and batch length before the borrowed
reply expires. Match the next command-started event against the first
handle and collection. Separately require the expected iteration order,
batch lengths and exhaustion. No reply is retained for another run.

## Background TTL removal

The [removal model](mongo80/retention.py) uses two fixed BSON dates,
86,400,000 and 1,600,000,000,000 milliseconds after the Unix epoch.
The lifetime is 1,600,000,000 seconds. Before and after observation,
require the server's UTC date to exceed the older date plus the
maximum one-hour bucket span and lifetime. It must precede the
newer date plus the lifetime. This precondition keeps the two inputs
on opposite sides of expiry.

The [TTL index](https://www.mongodb.com/docs/v8.0/core/index-ttl/)
must remove an array containing both dates, using the earlier one.
The other documents have only the later date, a string or no indexed
field. All three must remain. In a time series collection the older
[bucket](https://www.mongodb.com/docs/v8.0/core/timeseries/timeseries-automatic-removal/)
must disappear while the unexpired measurement with the same
identifier stays. Disabling automatic removal on another collection
must preserve both measurements.

Use each of those dates as the actual identifier in two clustered
collections. Only one has an expiration interval. Require one
clustered index on each, without creating a secondary TTL index.
The older document must disappear only from the expiring collection.
Check both final states again after all three removal waits.

The only permitted pending result is the complete earlier batch for
that namespace. Completion requires exactly the specified surviving
rows. The observation window is a harness budget. The manual allows
deletion to lag beyond one background pass. Primary handoff and
measurements of mixed eligibility in a single bucket remain open.

## Capped collections

For the [capped model](mongo80/capped.py), use one writer and an ordered
sequence of flat records. Each fits individually. After each successful
insertion append the new record and remove the shortest prefix needed to
satisfy both configured limits. Compute logical sizes using BSON element
lengths. Check forward and reverse natural scans, count, current byte
limit and explicit document limits. The selected large records cannot
fit in pairs after the cap shrinks. Exact storage allocation, concurrency,
oplog retention and growth on update remain open.

[Resizing](https://www.mongodb.com/docs/v8.0/core/capped-collections/change-size-capped-collection/)
updates the byte limit immediately. Existing excess records remain until
the next insert. A zero document limit removes the count restriction.
Check explicit flush, interruption, retained order and continued
eviction after reopening. An ordinary collection can be copied to a new
name with room for every document. Subsequent writes are independent.
[Conversion](https://www.mongodb.com/docs/v8.0/reference/command/convertToCapped/)
retains the namespace and recreates only the primary index.

### Tailable cursors

The [wire histories](mongo80/tail.py) follow a nonempty capped sequence
with an initial match. Keep a scan position after the last examined
record, including records that did not match. Return at most the batch
bound. Subsequent inserts extend the sequence. An empty batch preserves
the live handle, including after an [awaitData timeout](https://www.mongodb.com/docs/v8.0/reference/command/getMore/).
After explicit close, further reads must fail. A tailable find on an
ordinary collection fails. The examples exclude rollover at the cursor,
multiple writers, a completely empty initial scan and timing guarantees.

The [C histories](mongo80/tail_client.py) use public cursor calls and the
[published liveness example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/test-mongoc-cursor.c#L1618-L1655).
Allocation is local. The first next sends find. Observe the ID before
and after execution. On an empty continuation next returns false, there
is no current document or error, and more remains true. After a new
insert the same cursor returns that record. A setter changes the maximum
wait only before iteration. Require maxTimeMS on waiting continuations
with a positive configured wait and omit it on polling continuations.
Destroying the cursor releases its original handle.

### Commit progress during awaitData

Run the [commit-position schedule](mongo80/await_commit.py) only
in its own five-member replica set. The
[MongoDB regression case](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/replsets/awaitdata_getmore_new_last_committed_optime.js)
covers a change of committed position while a continuation is
pending. The contract below specifies both sides of that change.

1. Disable chaining and keep one member electable. Check the five
   greetings and configuration. Establish a default write concern
   of one, then replicate a 2,048-byte capped collection to all five
   members. Pause three secondary producers and wait for a new
   entry at each pause.
2. Insert two documents with two acknowledgments. Read them on the
   remaining secondary using a tailable awaitData cursor. Bind its
   nonzero ID. Require the secondary's committed timestamp strictly
   below the write timestamp and its applied position at or above it.
   Retain this applied timestamp and the matching election term.
3. Submit a refresh using that timestamp and term as
   `lastKnownCommittedOpTime`. Hold its insert-wait decision on the
   same secondary. Check the position inequalities again. Require
   evidence that the refresh has reached the pause before resuming
   the three producers.
4. Insert a third document with five acknowledgments. Its operation
   time must be strictly later than the retained timestamp. Wait
   until the reader's committed and applied positions cover the
   third write in the same term. Require the refresh still pending
   before releasing it.
5. The held request must return an empty batch before its
   180-second limit. Keep its cursor and namespace. The next two requests
   must yield only the third document, then an empty batch. Kill
   the cursor and require code 43 on further use.

Measure from before dispatch through the checked reply with a
monotonic clock. Report the offsets at the release barrier and
completion. A socket timeout cannot establish an early result.
The private controls target only the named secondary processes
and check entry relative to each observed enable count. They do
not supply public command evidence.

## Catalog and constraints

Each [catalog history](mongo80/catalog_cases.py) owns one private database.
The [catalog state](mongo80/catalog.py) contains the current collection
name, existence flag, named index definitions and validation policy.
Creation initializes the primary index. A rename changes the namespace
while retaining the data and indexes. A drop clears both. Recreating an
ordinary collection cannot resurrect either user data or secondary indexes.
Catalog listings are unordered and checked against the expected definitions.

For [paged indexes](mongo80/catalog_options.py) let `E` be the immutable
tuple of index definitions, each with a distinct name. Start with the
empty set of consumed positions `S`. Each response must contribute
`min(batchSize, |E| − |S|)` new positions. Match each name to its full
required definition and reject unknown names or positions already in
`S`. Publish the new set only after the whole response passes. Require
a live handle if positions remain, or zero on exhaustion. The histories
avoid exact final batch boundaries. Killing an open cursor cancels the
remaining enumeration. No ordering of index creation is imposed.

An index created [hidden](https://www.mongodb.com/docs/v8.0/core/index-hidden/)
is listed and maintained, with its uniqueness constraint still active.
Require hint rejection until unhidden. Exercise recovery and a later
hinted read of an intervening insertion. On a private set with one
data-bearing voter, cover `votingMembers`, `majority`, one and zero as
commit quorum. See [live quorum changes](#index-build-quorum) for
multi-node progress during a secondary interruption. The
authorization flags are tested only with access control disabled.

The [C catalog model](mongo80/catalog_client.py) distinguishes three
result types. The enumeration helpers expose cursors over the returned
documents. An [absent collection](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_find_indexes_with_opts.rst#L41)
produces an empty index cursor. The name helpers request `nameOnly`
and return string vectors, including an empty vector on no match.
[Collection existence](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_database_has_collection.rst#L30-L35)
returns a boolean and clears the caller's previous error on success.
Database listings use `admin`. Check the canonical index name helper
locally with ordered int32 and int64 directions. A batch creation call
uses supplied names or derives them from the keys and reports one
command. Observe catalog membership after each drop.

For a [partial index](https://www.mongodb.com/docs/v8.0/core/index-partial/)
with filter `P` on a single key `k`, the unique constraint quantifies
over pairs of distinct rows that both satisfy `P`. Apply this rule during
the build and to each prospective write. Moving out of the filter releases
a key. Moving in checks it before publishing any change. Unhinted queries
retain all qualifying rows even if the partial index omits some. Reject
partial indexes on `_id` or in combination with sparse. Explicit partial
hints, collation and compound keys remain outside this model.

The [TTL model](mongo80/index_conditions.py) covers an ordinary single key
and an integer interval in [0, 2147483647]. Zero is a real interval.
An existing non-TTL index can be converted with [`collMod`](https://www.mongodb.com/docs/v8.0/reference/command/collMod/).
Require the new value and, for a change, the previous value. Check the
catalog after rejected changes and after recovery. All rows here lack
dates or contain only dates in 2100 and later. These histories test
retention before eligibility. The [background removal](#background-ttl-removal)
history uses separate data to exercise expiration.

For scalar unique keys, compute the new key before publishing a write.
Exclude the same document from the collision test. A sparse index skips
missing fields. An explicit null is indexed. Visibility affects planning
and leaves uniqueness intact. The strict validator evaluates the proposed
post-image. A rejected single write leaves the original data unchanged.
The warn witness checks whether the write succeeds, with log contents
still open. Multikey constraints, competing failures and concurrent
catalog operations remain outside this slice.

Before adding a unique index, check the scalar keys of existing documents.
A failed build leaves the index set unchanged. For a rejected atomic
modification, the command itself fails. The
[published driver definitions](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/findOneAndUpdate-errorResponse.json#L39-L127)
require the conflicting key for duplicate writes and the failing document
identifier and details for invalid post-images. Test both through the
[C options API](mongo80/atomic_client.py). Failure of a missing index hint
has a command-level status check. The code is unspecified in that case.

### Conversion of a secondary index to unique

Use a single ascending integer key in a simple collation. The
[preparation procedure](https://www.mongodb.com/docs/v8.0/core/index-unique/convert-to-unique/)
and [modification command](https://www.mongodb.com/docs/v8.0/reference/command/collMod/)
define three states. An ordinary index admits duplicates. Preparation
preserves all entries and forbids inserting a new duplicate key. An
update retaining an existing key adds no such entry. Cancelling
preparation restores ordinary writes. Combine no other index change
with preparation. Reject an unprepared conversion and `unique: false`.

Partition the documents by key and retain identifier groups of size
greater than one. With conflicts, both trial and real conversion must
return error 359 with exactly these small groups. The shell example
names each `ids` member. A trial must have one enclosing array. For
an actual conversion the [published error response](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/collection-management/modifyCollection-errorResponse.json#L87-L115)
requires the field `violations`. The general rule allows either order
of groups and identifiers. The separate C example constrains its
particular pair to the published sequence. A clean
trial leaves the index prepared. A clean conversion returns
`unique_new: true`, makes uniqueness visible through the catalog and
enforces the constraint on later inserts. Flush and restart once in
the prepared state, preserving an existing conflict, and again after
successful conversion. Check the constraint on each side of recovery.
Oversized diagnostics,
concurrent index changes, compound and sharded conversion remain open.

### Observing an index before quorum

The [return-on-start case](mongo80/index_progress.py) registers a
single index with one of three voting members stopped and the default
commit quorum. Require an immediate acknowledgement and the active
build's UUID. The two
[catalog projections](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/list_indexes.idl#L174-L195)
must identify the same build. An exact repeat must retain that
identity. Reject a partially overlapping group with code 285. A hint
cannot use the pending index. Restore the absent voter and join with
`returnOnStart` false. Require a usable index, no remaining build
metadata and no second index from the rejected group. Check an
idempotent repeat after commit.

### Release catalog declarations and private storage profiles

The [declaration cases](mongo80/catalog_declarations.py) verify both
command replies and persisted index definitions. For an ordinary
primary index accept v1 or v2, use v2 by default and canonicalize a
supplied name. Check invalid combinations leave a reusable namespace.
After rejecting a scalar primary index or a nonnumeric flags value,
correct just that field. Check the primary index again. With no
pending drops compare the list with the flag disabled to requests
using invalid values and otherwise identical options.
For the internal temporary marker, reject a string and both
Boolean values on the same name. Check the empty catalog each
time and require creation with the identifier index after omission.
On this release a collection outside `local` cannot opt out of the
primary index. Follow the
[standalone example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/index9.js#L10-L26)
to exercise the opt-out and two idempotent explicit builds. Also check
a named clustered primary index, the fully expanded Canadian French
collation on a collection and inherited index, and absence of a stored
collation for simple binary comparisons.

On a standalone and an initialized single-member primary, start with
an absent collection. Follow the [direct creation case](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/create_new_indexes_no_conflicts.js#L31-L46)
for initial and subsequent builds. Check the automatic creation
flag, the primary and secondary definitions and the counts. Resubmit
the first index. Require a note and no further change. A [feature
gate](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/ddl/create_indexes.js#L46-L54)
limits the generality of the creation flag. The prediction is
specific to the pinned direct profiles.

Require an unrecognized index attribute to fail by default. The explicit
ignore option removes the attribute before storage. Inspect ready
indexes with and without build status, rejecting conflicting switches.
Check reversal of uniqueness by testing the same duplicate before and
after the change. For collection listing, a zero batch binds a cursor
with no rows. A single larger getMore must exhaust the two names with
no duplication. The pending-drop option cases cover parsing only.

The [storage schedules](mongo80/catalog_storage.py) separately observe
FCV and the default or explicitly enabled record ID flag. Test the
collection option, removal and preservation of data on the enabled
standalone. The separate [replica test](mongo80/record_replication.py)
starts all three voters with the same option enabled. Require physical
identity to agree across members and with the insertion, update and
deletion entries in each local oplog. Also verify 500 distinct int64
identifiers in a single insert batch, matching by document key across
members as in the
[release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/replicate_record_ids.js#L91-L113).
After removal, check all three catalogs and require the next insert
entry on each voter to omit its physical identifier.

The temporary collection case uses only a fixed
private replica replay of one create entry. Across the rename, bind
the same collection UUID and verify that omitted or false `stayTemp`
clears the temporary attribute and true keeps it.

### Published collection management

The [collection programs](mongo80/collection_management.py) rebind
each database and collection to a private namespace. For the two
image examples, create an empty collection before the specified drop.
Recreate it with capture enabled or explicitly disabled. Check that
the collection exists, apply the requested change through the
[database write helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L1444-L1475)
and read back the catalog entry on a replica. The existence check and
final catalog query are separate from the author's command event list.

For the conflicting conversion, start with two identical indexed
values. Require duplicate key 11000 on the third insert after preparation.
The next `collMod` must return false through the helper, expose server
code 359 and preserve the full conflict result. A sorted read must still
return the original pair. Six more cases check clustered definitions
and time series creation, including the historical measurements under
the existing TTL-disabled standalone profile. These nine links cover
the published assertions recorded in the source ledger. They leave
concurrent DDL and oversized diagnostic replies open.

The command page labels its write-concern flag `w`. The
[driver specification](https://specifications.readthedocs.io/en/latest/read-write-concern/read-write-concern/)
includes this command among writes. The
[C append implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-concern.c#L419-L430)
places that field inside `writeConcern`. Check local append results
for explicit integer values one and two, then exercise a client write
command with one, a structured comment and a command-started event.
Require the reply and success flag to reflect the command outcome.

### Cluster catalog on 8.0.10 and later

The manual explicitly calls this stage unsupported and warns that
its format can change. Exercise selected documented fields in the
pinned patch profile. Accept extra fields. Do not infer guarantees
for a different patch. Use a database aggregate with this stage first
and match a private namespace. A database lists its own collections.
Admin can see the selected namespace across databases. A dropped
namespace disappears. A new collection with the same name acquires
a new UUID. Use the identifier already bound by listCollections for
each ordinary collection. Check the current source, pipeline and
read-only status of a view after modification.

In the router profile the one config shard holds the collection.
After sharding require the current shard key and retain the UUID.
Only request the shard array explicitly. For the balancing option
observe changes to the collection switch, automatic merging and
chunk size. Check the [numeric MiB value](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/list_cluster_catalog.js#L72-L82)
and the documented integer representation independently. Leave physical
distribution across multiple shards, authorization and time series open.

### Proximity and measured distances

For each document with one indexed point satisfying the residual predicate,
compute an interval [a, b] for its distance to the specified center. Keep a
document when the whole interval lies in the inclusive distance window.
Discard it when those intervals are disjoint. Otherwise decline to predict.
Order the retained rows by distance only if consecutive intervals are
strictly separated. An explicit find sort then reorders the result before
skip and limit. Check that order across cursor batches.

Use exact integer Euclidean lengths in the planar stage examples. For
spherical calculations use the short angle defined below, with an absolute
numerical allowance of 1e-12 radians and exact zero for identical input
coordinates. A spherical legacy center uses radians. A GeoJSON center uses
meters. For this bounded profile, interpret the documented approximate
radius of 6378.1 km at its displayed precision, giving [6378050, 6378150]
meters. The allowance and rounding interpretation are test choices. They
do not prescribe an internal Earth constant. Apply a positive multiplier to
the output interval after filtering. Require the reported location to equal
the selected indexed value when requested.

Reject missing indexes, non-Point GeoJSON centers in the LineString
examples, negative query limits, misplaced proximity stages and a missing
distance field. Require the indexed field name with two sphere indexes.
The model leaves ties, multivalued locations, nonpoint distances and time
series open. It avoids bounds on flat legacy near searches while the
near and maxDistance pages describe their units differently.

### Point membership in geospatial regions

For a legacy coordinate pair, compute planar distances in coordinate units.
For a spherical point at longitude and latitude (λ, φ), use radians in
`p = (cos φ cos λ, cos φ sin λ, sin φ)`. The short angle between unit
vectors is `atan2(|p × q|, p · q)`. This includes a short arc across the
antimeridian. A cap compares that angle to its radius. The flat circle,
box and polygon take legacy coordinate pairs in the query. For an
unindexed stored GeoJSON Point, check coordinate ranges and apply the
planar test to its coordinates. Missing locations, null and empty
arrays never select a point in these histories.

For strictly convex planar polygons, orient each edge normal toward
the other vertices using homogeneous coordinates (x, y, 1). A point
must lie on the positive side of every edge. Refuse predictions
within 1e-9 of a tested distance threshold or limiting signed edge
product. For GeoJSON points in polygonal regions, intersection and
containment agree away from edges.

The [release comparison tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/index/geo/geo_allowedcomparisons.js#L41-L70)
distinguish point conversion from the required shape of the query.
Each mixed example adds one GeoJSON Point with the same coordinates as
a legacy pair and another outside the region. Check the complete result
and retain the three manual exclusion predictions independently. Reject
a Polygon document inside `$polygon` and bare coordinate arrays under
`$geometry`. A correctly formed Polygon must still work afterwards.

### Great-circle arcs and regions

The [spherical evaluator](mongo80/geo_arcs.py) uses a gnomonic
projection centered on a query vertex. Divide the east and north
components of each unit vector by its component in the direction
of the center. Shorter arcs of great circles project to straight
segments, so a proper crossing in the projection is a crossing on
the sphere. This handles longitude wrap and the northward curve
of a short arc between two points at 60° north.

Each connected shape in these cases fits in the common open
hemisphere. Require a projection depth above 0.001. An isolated
point in the opposite hemisphere is outside. Reject predictions
when contact with a segment is numerically uncertain. Within this
domain check simple closed rings, exclude holes and use crossing
parity for interior membership. Concave outlines are allowed.

For `$geoIntersects` accept a proper crossing or interior overlap
between any two components. For `$geoWithin` require each stored
component to fit inside one region without crossing its boundary.
Even if all vertices of a stored polygon are inside the exterior,
reject containment if its area covers an excluded hole. For
`$centerSphere` with radius less than π/2 the cap is geodesically
convex. In that case it suffices to check its stored vertices.

The [cases](mongo80/geo_arc_cases.py) cover lines, polygons,
multipart objects and single-level geometry collections. Run
each find with and without a 2dsphere index. On the indexed
collection compare an ordered aggregation and a count. Require
the original documents to remain visible. On a separate indexed
collection reject a self-crossing ring, a protruding hole,
overlapping holes, nested holes and an exterior specified after
its hole. Check the item error on each insert, command errors on
both query predicates and the unmodified rows. Shared boundaries,
near-tangent edges, larger-than-hemisphere polygons, arbitrary
coordinate systems and antipodal edges remain outside these cases.

Region membership must survive creating a single index and, in the sphere
recovery case, a restart. Require valid scalar precision for the planar
index and ordered cell levels for the sphere index. Check failed builds
with a catalog read. Preserve supplied options in the listing. Version 3
always indexes points at leaf resolution. Use the configured level range
for nonpoint coverings, with both endpoints in [0, 30]. The wire cases
exercise the selection result for points and leave the
choice of query plan open.

### Queryable Encryption declaration and access boundaries

The [type matrix](mongo80/schema_types.py) checks each of the
[21 public BSON names](https://www.mongodb.com/docs/v8.0/reference/bson-types/)
in two modes, as a single query document and as the sole entry in
an array. Check the name independently of eligibility for the mode.
The query selector group `number`, a quoted type code, an empty
name and a case change are outside the named BSON types.

| Configuration | Prediction from the [8.0 table](https://www.mongodb.com/docs/v8.0/core/queryable-encryption/reference/supported-operations/) |
| --- | --- |
| Equality | Allow all except array, object, decimal and double. |
| Range | Allow date, decimal, double, int and long. Supply like-typed bounds and precision for decimal and double. |

Start with no owner. For a rejected declaration, require no owner
or state collections and change just the BSON name to a supported
one. On success check the catalog UUID, field, synthetic key id,
state names and query configuration. The reply may use either
declared query representation. Repeat with monitored C database
commands. These are empty catalog tests. They make no claim about
the processing of encrypted values.

Repeat all 21 names with `queries` absent. Verify each unindexed
declaration and require the stored schema to omit `queries`. The
primary checks follow the configuration table and creation guide.
Check a separate implication on the same responses. If value
eligibility is also required at declaration time, creation must
fail and the subsequent listing must be empty for these names.

| Declaration | Additional names excluded by the value interpretation |
|---|---|
| Equality, with either query representation | minKey, maxKey, undefined, null, javascriptWithScope |
| Unindexed | minKey, maxKey, undefined, null |

The [release equality tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/crypto/fle_crypto_test.cpp#L1682-L1695)
cover all nine equality exclusions, including the four in the
configuration table. The [unindexed examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/crypto/fle_crypto_test.cpp#L1414-L1427)
include JavaScript with scope. The [manual's field restrictions](https://www.mongodb.com/docs/v8.0/core/queryable-encryption/reference/supported-operations/#unsupported-field-types)
cover automatic operations on four value types. Neither source
specifies that the catalog enforces the same list. Keep the
implication as an independent prediction, with no payload error
number transferred to the create command.

[Omitted schema fields](mongo80/schema_limits.py) have two
separate source questions.

* The [8.0 creation guide](https://www.mongodb.com/docs/v8.0/core/queryable-encryption/qe-create-encryption-schema/)
  requires both bounds for double and decimal range declarations.
  The [release validation examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/crypto/encryption_fields_validation_test.cpp#L146-L167)
  and the C driver's [double](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/client_side_encryption/unified/fle2v2-Rangev2-Double-Correctness.json#L55-L80)
  and [decimal](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/client_side_encryption/unified/fle2v2-Rangev2-Decimal-Correctness.json#L53-L78)
  fixtures allow omission with no precision. Require creation and
  catalog readback for the concrete examples. Score the guide's
  rejection independently, including agreement of driver and reply
  error codes within one call.
* The same guide requires `bsonType`. The
  [release field declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/crypto/encryption_fields.idl#L118-L143)
  marks it optional. Submit one field with a path and unique UUID
  and no queries. Require rejection and absence under the guide.
  Independently require success and a stored field without a type
  or queries under the optional reading. Issue no further create
  that depends on either outcome.

Also reject the reserved identifier path or a repeated key id
and then repair just that field. A separate declaration contains
four unindexed paths, including two dotted paths. Match every
field once by its path, BSON type and synthetic UUID.

These [schedules](mongo80/encrypted_metadata.py) use synthetic metadata
and an ordinary collection. They contain no keys, encrypted data or
external service. Under [create](https://www.mongodb.com/docs/v8.0/reference/command/create/),
omit either the required field path or key identifier. Require rejection,
an empty name lookup before and after, then successful ordinary creation
under that name. Use the generic C command. The dedicated database
helper has a separate workflow involving auxiliary collections.

With access control enabled, check an unauthenticated connection and
then a disposable user with find alone. Neither can invoke
[metadata compaction](https://www.mongodb.com/docs/v8.0/reference/command/compactStructuredEncryptionData/)
or insert through [bulkWrite](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/).
Send an empty compaction map. Use the same ordinary insert with and
without a schema on the namespace entry. The C driver's published
command example supplies the envelope shape. The bulk command grammar
determines its placement. Check the C failure event and response and
read the original document after each attempt. An unavailable command
or rejected input can mask privilege enforcement.

The separate [catalog schedules](mongo80/encrypted_catalog.py) declare
equality and range queries on a replica. Accept a query document or a
singleton array and preserve explicit bounds, widths and state names.
Check the field path, type and identifier on the stored schema. Reject
incompatible collection options, invalid range parameters and state
names belonging to another collection. Treat a supplied legacy ECC name
as invalid in the current format. This is an interpretation of removal
and the 2.6.1 absence check. It does not prescribe a server error number.

Use empty clustered state collections, a supporting index and inert
binary input to exercise compaction. Require zero counters and no
temporary collection on success. Check both padding boundaries, a
missing entry and out-of-range values. After each invalid factor check
the catalog and empty state, change just the factor to the nearest
boundary and check the counters and empty state again. For a nonbinary value, the
[coordinator phases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/s/compact_structured_encryption_data_coordinator.idl#L39-L46)
allow a rename before the failure. Check this ordering on the pinned
release by binding the original queue UUID. Require that UUID under
the temporary name and a distinct replacement queue. Retry with valid
metadata, check zero work, verify the same application collection and
require the temporary name to disappear.

The [C helper lifecycle](mongo80/encrypted_catalog.py) checks the
[published creation example](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/json/client_side_encryption/unified/fle2v2-CreateCollection.json#L311-L366)
using explicit schema options without configuring automatic encryption.
Check the ordered calls to create both clustered state collections,
the application collection and its supporting index. Read the full
private database catalog and indexes. If the application declaration
lacks a key identifier, require a server error and two surviving state
collections. In both branches drop state before owner and repeat the
drop. Verify the empty catalog each time. These derived cases do not
claim execution of the gated unified test.

For [plain field reads and writes](mongo80/encrypted_crud.py), put
`encryptionInformation` on the command or the single namespace entry
for a bulk. Supply the map by itself or with version one and an explicit
false recursion flag. Use the ordinary state transition for fields
outside the declared encrypted path. Verify all resulting documents
and both empty state collections. Reject a missing schema, unknown
member or string recursion flag before executing the operation.
An omitted encrypted field is legal. Storing plaintext at its path
produces item error 121. Check immediate reuse of that primary key.

Apply the [8.0 restrictions](https://www.mongodb.com/docs/v8.0/core/queryable-encryption/reference/supported-operations/)
to this envelope. Require a preimage for a successful findAndModify
and a separate read of the changed document. Reject a projection or
postimage. Reject a multi-update and a two-namespace bulk. Check the
unaffected namespace as well.

Keep a separate [scope decision](reviews.json) for multi-delete.
The supported operations table covers encryption-capable drivers.
Check the stronger reading that the wire request itself must fail.
In parallel apply the raw
[limit-zero declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/ops/write_ops.idl#L327-L341)
to two ordinary documents. Require the exact deleted count and read
all three collections. A successful raw command supplies no evidence
that encrypted multi-delete is supported.

The fixture contains no key material or encrypted values. Automatic
and explicit encryption, encrypted queries and compaction of nonempty
encrypted state need separate evidence.

### Hosted search indexes on a self-managed replica

Extract the replica cases shipped in libmongoc's index management
suites. A singular creation produces a one-element models array.
Plural creation supplies the array directly. Update and drop name one
index. Listing lowers to a collection aggregate with a list stage and
cursor options. Each distinct request has a driver example explicitly
requiring an error mentioning Atlas. The replica profile must reject
it without a cursor. Check the ordinary index listing and the stored
document after each failure.

The [source audit](../../../tests/mongodb/contract/published_search.py)
links 13 published input programs to nine request shapes. The
[C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/operation.c#L3530-L3716)
uses a generic collection command or an aggregate cursor. The event
must identify the private database in both the name getter and the
assembled `$db` field. Twelve cases require the Atlas diagnostic.
One drop example only requires failure. It shares an identical
input with a stricter example. No positive hosted-service behavior
is implied by these checks.

The [update](https://www.mongodb.com/docs/v8.0/reference/command/updateSearchIndex/)
and [drop](https://www.mongodb.com/docs/v8.0/reference/command/dropSearchIndex/)
grammars also accept a string ID instead of the name. Check the
exclusive choice offline. Send the ID alone, neither selector and both
through raw commands and the generic C API. Reject these attempts on
the local replica without assuming which validation runs first or
requiring a particular error message. The C command must preserve
omissions. Keep the original driver cases and their explicit Atlas
errors separate. The field ledger follows each element of the
[indexes array](https://www.mongodb.com/docs/v8.0/reference/command/createSearchIndexes/)
while retaining the original table labels.

The language analyzer and multiple-index examples supply static
and dynamic mappings. The update example supplies an exclusion
document for stored source. Check both forms of stored source, an
empty custom analyzer list and the shape of a synonym mapping in
paired create and update attempts. Offline, require explicit field
mappings when dynamic indexing is disabled or omitted. A local
rejection cannot establish that a definition is accepted on a
hosted deployment.

On the [private service profile](mongo80/search_service.py), require
the same definitions to reach the management peer, together with
the collection UUID, ordered index models and the user's exact
selector. Retain the returned identifiers for the name and ID update
examples. Check successful server replies against scripted service
receipts. A missing field in a forwarded definition fails the check.
These programs cover request transport and response handling. The
peer performs no indexing or hosted validation.

The generic C collection command returns false with the reply and server
error. Aggregation reports the error while iterating the cursor and
yields no documents. Monitor the started command and keep a requested
batch size inside the cursor document. The pinned unified operation names
are inputs to this audit. They do not imply dedicated C entry points.
Hosted success, asynchronous index creation and search execution remain
outside this profile.

### Full-text queries

For a version 3 text index on one field, the
[model](mongo80/fulltext.py) searches strings and arrays of strings.
Require the index and reject a second text index. Read the current
contents after index changes or recovery. For
[`$text`](https://www.mongodb.com/docs/v8.0/reference/operator/query/text/)
match any included complete term, require a quoted sequence and
exclude all negated terms. A purely negative search matches nothing.
The bounded English vocabulary includes the documented blueberry
stem example. The `none` language keeps stop words and suffixes.
The model includes document language overrides and independent
case and accent switches. Reject forbidden hints, natural sorts and
clause positions. Require an initial match stage in aggregation.
For an ordinary find or a leading `$match` query predicate with a text
disjunction, allow an indexed alternate equality and return each match
once. Check overlap, disjoint sets and rejection of an unindexed branch.
The [match syntax](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/match/)
distinguishes query predicates from expressions introduced with `$expr`.
Reject `$text` inside the expression form of `$or`. Test the broader
reading of the prohibition separately on both indexed predicates.

[`$meta`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/meta/)
with `textScore` requires text search. Project a finite number in
place of an existing field if requested. With visible scores, check
the full matching multiset and nonincreasing order independently.
Do not impose an order for equal scores. With a hidden sort key,
check membership only. The [examples](mongo80/fulltext_cases.py)
leave the scoring formula, weighting effects, unrestricted language
rules, compound text indexes and phrase punctuation open.

### JSON Schema and validation levels

The [schema predicate](mongo80/schema.py) follows the
[`$jsonSchema` keyword table](https://www.mongodb.com/docs/v8.0/reference/operator/query/jsonSchema/)
and its linked [validation draft](https://www.ietf.org/archive/id/draft-fge-json-schema-validation-00.txt).
Compile every subschema before visiting an instance, even under
absent properties and unused alternatives. Reject the six named
omissions, unknown keys and JSON type `integer`. The BSON extension
distinguishes `int` and `long`. A type test applies to the instance
as a whole. Missing fields fail a required check. A present null
is a value. Other type-specific constraints apply only to instances
of the relevant type.

Conjoin keywords. For objects match all applicable named and pattern
schemas per field. Check the additional-properties rule only when
neither matched. Property dependencies require the named keys.
Schema dependencies test the whole object. A single item schema
applies to every element. Tuple schemas constrain existing positions,
with overflow handled by `additionalItems`. Check scalar uniqueness
by BSON numeric equality, keeping booleans distinct. Count Unicode
characters and use the bounded regex language. Numeric bounds and
multiples use exact eighths. Check the number of passing branches
for `allOf`, `anyOf` and `oneOf`, and invert `not`.

Use the same predicate for finds, match stages, multi-update and
delete selection and collection constraints. On invalid declarations,
leave the namespace and previous validator unchanged. Apply
[strict validation](https://www.mongodb.com/docs/v8.0/core/schema-validation/specify-validation-level/)
on inserts and updates. For moderate validation, an update to an
already invalid document may leave it invalid. Once repaired, its
next update must satisfy the schema. Check the prior image at each
write. Bypass applies only to the requesting operation.

The [histories](mongo80/schema_cases.py) include negated migration
queries, atomic errors and a durable restart. Decimal bounds,
object and array enum equality, full error trees, broader regular
expressions and non-simple collation remain open.

### Standard views

On [creation or modification](mongo80/catalog_names.py), require
a nonempty source name. The
[create declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/create.idl#L125-L132)
and [collMod declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/coll_mod.idl#L141-L148)
name the same validator. An empty source leaves the new name absent
or preserves the existing view. For modification, verify the old
catalog entry and matching document. Then supply a different local
source, retain the filter and require the new definition, no matching
rows and both original source collections unchanged.

The [view catalog](mongo80/views.py) stores a source name, a pipeline
and a comparison setting for each view. On a read, resolve an acyclic
chain of at most four views down to the current base documents. Apply
each pipeline from the base outward, then the caller's query. The
[manual](https://www.mongodb.com/docs/v8.0/core/views/create-view/#aggregation-optimizations)
allows internal optimization. Check only the observable composition.
This domain preserves distinct integer identifiers. A successful
`collMod` replaces the stored source and pipeline, including for future
reads through a dependent view. Dropping a leaf view leaves the source
intact. Full listings expose the source, pipeline and read-only status.
Check reads and catalog membership after a durable restart.

Use the [aggregation command index](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/interface/)
to check one population with four operations. The view admits rows
with nonnegative value. The caller selects a positive group key.
On the base collection combine both predicates. Each match contributes
one to the count and one value to the sum for its key. Require
`distinct` to return every matching key exactly once. Require one
group per key with its count and sum, ordered by key after sorting.
On the collection, inline map-reduce must return the same key and
sum pairs in any order. Calculate all expected replies in advance.

The [paired histories](mongo80/view_cases.py) begin with four matches
across three keys. Move a negative value to zero, move one key to
zero and make another value negative. The view and base queries now
select three records across two keys. After deleting the positive
keys, require empty distinct, aggregate and inline results and exact
zero counts even though one record remains. Read the base in primary
key order after each round. Exercise the same transitions through
the C driver's simple command interface in another database.

An omitted view collation uses binary comparison even over a collection
with a non-simple default. A view over a view must have the same
collation, and reads cannot override it. A forbidden output stage
prevents publication, including inside the tested nested pipelines.
Reject renaming and the specified positional and array projections.
For a valid single write to a view, require an error and unchanged
source data. A command supporting indexed statement errors can signal
failure there with zero affected rows. Do not constrain the specific
error identity. `findAndModify` must fail at command scope.

For [distinct](https://www.mongodb.com/docs/v8.0/reference/command/distinct/#arrays-in-collections-and-views)
traverse the requested path before collecting distinct scalar values.
Each explicit numeric position selects an array element. Expand a
terminal array by one level. The modeled paths must be present and end
in integers, strings or arrays of these values. These rules apply to
ordinary collections and standard views. The [release view suite](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/views/views_find.js#L70-L75)
allows a natural sort and hint. Check the complete unordered result
for each. With `singleBatch` and batch size one, a limit of one
returns the first row and closes the cursor. Without that limit, forbid
an open cursor and separately check acceptance of the unbounded request.

## Audit prerequisites

The [configuration checks](mongo80/audit.py) use a self-managed
standalone without an audit destination. The general compatibility
notices list Community and Enterprise. The
[auditing guide](https://www.mongodb.com/docs/v8.0/core/auditing/)
describes the self-managed facility for Enterprise. Both
[`getAuditConfig`](https://www.mongodb.com/docs/v8.0/reference/command/getAuditConfig/)
and [`setAuditConfig`](https://www.mongodb.com/docs/v8.0/reference/command/setAuditConfig/)
require auditing to be enabled. Require a rejection before, during and
after an attempt to set the documented collection event filter.
Both commands were deprecated in 7.1 in favor of `auditConfig`.

[`logApplicationMessage`](https://www.mongodb.com/docs/v8.0/reference/command/logApplicationMessage/)
requires the cluster administrator role or an inheriting role under
authorization. Check a fresh unauthenticated TLS connection and a
separate authenticated C client holding only the user administration
role. Require an error message and continued service. An unavailable
command can mask a role check. These are rejection cases only.
Enabled auditing, access enforcement with the feature installed,
runtime configuration changes and event delivery remain open.

## Clean shutdown

The [lifecycle model](mongo80/lifecycle.py) treats
[`shutdown`](https://www.mongodb.com/docs/v8.0/reference/command/shutdown/)
as an operation on a private standalone. Each history owns its
loopback connection, process and data directory. A command sent to an
application database must fail and leave the server responsive. An
authenticated account administrator without the cluster action must
receive code 13 through the C driver and retain the same identity.

The positive outcome is a closed connection and a verified
[exit code of zero](https://www.mongodb.com/docs/v8.0/reference/exit-codes/)
after the request. The command reference does not guarantee a reply
before process exit. If bytes arrive they must form exactly one
complete success response for this request. The coverage matrix
counts this as an exit without a required reply. Neither a network
error nor a successful reply alone satisfies the rule.

For [clean shutdown](https://www.mongodb.com/docs/v8.0/tutorial/manage-mongodb-processes/),
write a document with `w: 1`, request normal termination and reopen
the same store without an external signal. Read the exact document.
This is a different durability boundary from interruption after a
journal acknowledgment or explicit flush. Memory excludes this
restart. Force and timeout options are exercised without concurrent
work. Quiescence timing, active operations, granted user shutdown,
replica stepdown and index build recovery remain open.

## Live TLS certificate replacement

The [certificate model](mongo80/certificates.py) starts with two
distinct local certificates issued by a temporary authority for the
same loopback address. Both must validate under that authority. A
private standalone requires TLS and accepts connections without client
certificates. This deployment has no users, client credentials or
application data. Only the fixed file histories can use it. Trust the
locally generated public leaves as inputs. Never save a server reply,
private key, account credential or log as an expected value.

The [8.0 command](https://www.mongodb.com/docs/v8.0/reference/command/rotateCertificates/)
reloads the configured path. Send all rotation requests over the
initial socket. Every probe checks a verified peer certificate and
the standalone hello predicate. A fresh probe opens a separate
connection with a new TLS context and the same authority.

| Input at the configured path | Required status | Initial connection | Fresh connection |
|---|---|---|---|
| Missing file | Failure with detail | Original leaf | Original leaf |
| Empty bundle | Failure with detail | Original leaf | Original leaf |
| Valid replacement, also after either failure | Success | Original leaf | Replacement leaf |

The optional message has its own success case and must appear in new
server log bytes. Require one of the Boolean statuses in the command
manual or the numeric statuses 1 and 0 in the [driver event rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#succeeded-or-failed).
The [C driver](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-rpc.c#L172-L185)
interprets the status as a Boolean. Other truthy values do not qualify.

In a separate TLS deployment with authorization enabled, create two
disposable SCRAM users and require the cluster action
`rotateCertificates` for an in-place reload. The identity with only
`logRotate` must receive code 13. Concurrent reloads, different trust
anchors, revocation, expiry, encrypted bundles, audit output and full
certificate metadata logging remain open.

## Rotating a private server log

Use a fresh standalone with its own file and append enabled. Require
a completed admin ping as a setup condition before observing files.
This extra startup check earns no command coverage. The
[command](https://www.mongodb.com/docs/v8.0/reference/command/logRotate/)
on the admin database accepts `server` for the server log. A separate
libmongoc call uses the integer selector `1` for all enabled logs.
An unknown selector or a call on an application database must fail
while retaining the original log name, identity and prior bytes.

The [file model](mongo80/rotation.py) takes two observations from the
private directory, one on either side of the operation. In
[rename mode](https://www.mongodb.com/docs/v8.0/tutorial/rotate-log-files/),
the original file acquires a UTC suffix of the form
`.YYYY-MM-DDTHH-MM-SS` within the observed interval. In reopen mode
the owner first moves the file and the server reopens the original
name. Both modes require a distinct active file, preservation of the
original bytes on the original file, and the supplied comment among
new log entries. Check the string selector `server` and the combined
selector `1` in each mode. A missing comment fails the schedule even
if rotation succeeded. Both modes also run in separate deployments with the optional
comment omitted. A fresh connection must add activity only to the
active file. No log content leaves the adapter. Audit destinations,
signals, concurrent rotation, startup collisions and file errors are
outside these histories.

### Command diagnostics across rotation

Use independent deployments for the [diagnostic logging](https://www.mongodb.com/docs/v8.0/reference/command/profile/)
cases. Keep the profiler disabled, set the threshold to −1 ms with full
sampling and read the settings back. This follows the pinned release's
[logging tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/log_format_slowms_samplerate_loglevel.js).
Run these checks in each file mode for both selectors, with and without a
rotation comment.

* A `find` on an absent collection must close empty. Require one fresh
  [structured command record](https://www.mongodb.com/docs/v8.0/reference/log-messages/)
  in the original file. Use the same tag containing a quoted string and a
  non-ASCII character as the tagged rotation.
* Match one slow operation (identifier 51803) for the rotation in the
  new file and none in the archived tail. Check the first command key,
  selector type and value, database, and exact comment or its absence.
  A nested command, another operation with the same tag or a duplicate
  record cannot satisfy this requirement.
* After activity on a new connection, require both commands in order
  from the [global log](https://www.mongodb.com/docs/v8.0/reference/command/getLog/).
  The archive must remain unchanged. File and buffer checks have separate
  verdicts. A missing record leaves the remaining independent observations
  valid only after the file and reply checks have passed.

Use an uncredited ping on the same connection before sampling each
command's file output. This puts the observation after command completion.
These cases test the command details emitted under explicit diagnostic
settings. They give no credit to the default `log.comment` requirement.

## Version and outgoing connections

The [node administration model](mongo80/node_admin.py) assumes an
initialized 8.0 deployment without an upgrade in progress. Read
`featureCompatibilityVersion.version` with `getParameter` and require
8.0 on each side of a repeated request for 8.0. The pinned default
table ends with 7.0 deployments. Treat 8.0 as a profile prerequisite.
Require [confirmation](https://www.mongodb.com/docs/v8.0/reference/command/setFeatureCompatibilityVersion/)
on admin, with separate negative cases for omitted and false values.
Exercise the option for a bounded wait on the primary. The schedule
contains no upgrade, downgrade or target other than 8.0.

The [coordinated phase checks](mongo80/version_phases.py) issue the three
phases with a shared timestamp on an initialized shard. On a separate
replica set, score the confirmed no-op and the declared shard scope
independently. Keep the complete start request while substituting an
unknown phase or a wrong type for one coordination field. Require a
stable version without a pending transition after every request.

For [outgoing connection cleanup](https://www.mongodb.com/docs/v8.0/reference/command/dropConnections/),
use only the private listener or an incomplete localhost name.
Require the command to ignore entries without a port. A string in
place of the entire array or use outside admin fails. Verify the
incoming connection remains usable on every path. This profile cannot
establish that a live remote pool was drained.

Over TLS give each of two temporary users `getParameter` and exactly
one of the two management actions on the cluster resource. Verify
identity, access to the appropriate command and code 13 for the other.

## Node maintenance

The [maintenance model](mongo80/maintenance.py) leaves document and
index contents invariant across `compact`, `autoCompact` and successful
`reIndex`. Preserve uniqueness, hidden index metadata and ordered
reads. Use separate counters for an estimate and a completed foreground
pass. Both are nonnegative integers. Neither entails a reduction in
file size. A replica primary needs explicit force for compaction.
Rebuilding is a standalone operation. A router rejects all three.

The [background controller](https://www.mongodb.com/docs/v8.0/reference/command/autoCompact/)
starts disabled. Starting continuous operation sets the active state.
Reject changing the target while active. Stop or restart clears the state.
Check an identical second enable for success or a busy error. In
both cases the changed target must still fail, then succeed after
a stop. Check rejection of the identical request separately.
The [blocking rule](https://www.mongodb.com/docs/v8.0/reference/command/autoCompact/#blocking)
instructs clients to disable background work before changing options.
The [release workload](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/concurrency/fsm_workloads/auto_compact.js#L85-L118)
retries both transitions on ObjectIsBusy (314). On the wire require
success within a 30 second test budget for a stop immediately after
a successful start or a start immediately after a successful stop.
Retry only the same operation following a busy reply. Retain separate
first-attempt checks on the simple C calls.

A second C application explicitly repeats the two transitions on its own
standalone node. The [simple command](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/doc/mongoc_client_command_simple.rst)
must produce one matching command-started event for each call. Require
a false return, nonempty error and failure reply with code 314 before
waiting one millisecond and repeating the same encoded request. Allow
at most ten repetitions after the first attempt. Require success for
both transitions, then verify the indexes and the data. Preserve the
number of C calls per successful transition in the report. The original
single-call checks keep their own verdict even if the second application
succeeds.

The two additional `server-faults` programs use a separate standalone
test process each. Enable [failCommand](https://github.com/mongodb/mongo/wiki/The-failCommand-fail-point)
only around restart or immediate stop, returning code 314 twice or
ten times respectively. Check every scheduled refusal before accepting
success. Disable the point and verify the exact increase in its entry
count. Continue to check ordinary command events, indexes and data.
These are tests of an application loop. They add no unified driver
assertion sites and give no evidence about spontaneous busy frequency.

A one-pass request has no fixed completion time. Its history ends without another
configuration request. Use a private process for every background case.
Check the distinction between the cluster action for background work
and the per-collection actions for foreground compaction and rebuilding.
Concurrent foreground calls, interruption, secondary operation and
physical space recovery remain open.

## Index build quorum

For [one builder](mongo80/index_quorum.py), record the complete name set,
quorum, voting population and whether it is in progress. For `N` voters
that all store data, `votingMembers` requires `N` prepared nodes and
`majority` requires `floor(N/2) + 1`, including the primary. Explicit
positive thresholds in this model do not exceed `N`. An initial zero
disables voting. Only a live voting build can accept a change addressed
to its entire name set. A rejected change leaves the threshold intact.
The [command reference](https://www.mongodb.com/docs/v8.0/reference/command/setIndexCommitQuorum/)
specifies names as strings in its field description and example.

A completed build or no build at all gives a negative wire case.
Verify the catalog and constraint after the rejection.

The [live schedule](mongo80/live_quorum.py) interrupts one secondary
after all three voters show a common document. Start one two-index
build with `votingMembers` on a separate socket. During the wait,
require both new definitions in [listIndexes](https://www.mongodb.com/docs/v8.0/reference/command/listIndexes/).
Reject a partial name set and a query hint on the unready index.
Allow an insert before the [final constraint check](https://www.mongodb.com/docs/v8.0/core/index-creation/#constraint-violations-during-index-build).
Any reply from the build before the complete quorum change fails the
history. Keep the group membership fixed at three throughout.

Change the vote requirement to majority with distinct keys. Require
success, both usable indexes, the concurrent data and enforcement of
uniqueness. With a duplicate key inserted during the wait, change the
threshold to two and require the builder to fail. Neither index can
remain and both rows must survive. Tag sets, resumption and members
that skip index builds remain open.

## Plan cache and index filters

The [plan cache profile](mongo80/plan_cache.py) models a collection
with distinct single-field indexes. Index filters are
[deprecated in 8.0](https://www.mongodb.com/docs/v8.0/reference/command/planCacheSetFilter/).
The filter key consists of the field and operator pairs of one or
two integer predicates, the sort, inclusion projection and collation.
Equality and greater-than have different keys. Changing the integer
alone leaves the key unchanged. Store the latest creation predicate
and the allowed index names or key patterns for that key.

[`planCacheListFilters`](https://www.mongodb.com/docs/v8.0/reference/command/planCacheListFilters/)
enumerates exactly that map, ignoring order. For unset components
accept omission or an empty document as in the
[removal examples](https://www.mongodb.com/docs/v8.0/reference/command/planCacheClearFilters/).
For French collation require `fr` and validate any returned options
against the [locale defaults](https://www.mongodb.com/docs/v8.0/reference/collation-locales-defaults/).
Clearing plans preserves filters. Clearing a filter by shape leaves
other filters intact. Clearing all or restarting empties the filter map.

The `explain` planner reports whether a filter applied. A filter
restricted to a nonexistent index forces a collection scan for
the plain find in this domain. An explanation cannot populate the
cache. Check empty [`$planCacheStats`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/planCacheStats/)
and reject a later stage position, facet nesting, majority read
concern and `allHosts: true` on standalone.

For two independently usable single-field indexes, the first
multi-candidate find produces an inactive [plan entry](https://www.mongodb.com/docs/v8.0/core/query-plans/).
Repetition may change its activity according to measured work.
Require stable opaque hexadecimal identifiers for a given shape
and index set, including after eviction by an explicit clear.
Require equal `queryHash` and `planCacheShapeHash` in each entry.
Observe two shapes together, clear only the equality shape using
new literal values, then create an index and require an empty cache.

The [version field](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/planCacheStats/#output)
is described as numeric. A [worked example](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/planCacheStats.txt#L444-L497)
uses quoted identifiers. The [release plan cache tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/sbe_plan_cache_api_version.js#L48-L64)
require the strings `"1"` for classic entries and `"2"` for the
slot-based engine. Track the numeric representation
separately in `cache.version`. The engine choice, work amount and
cache key bytes remain implementation-specific.

## Restricted administration

The anonymous TLS principal and a principal limited to `find` on
one collection cannot perform cluster recovery. Send
[`cleanupReshardCollection`](https://www.mongodb.com/docs/v8.0/reference/command/cleanupReshardCollection/)
on the admin database and require an error. Separately give a private
router an incomplete namespace and verify both the original ownership
counts and all records.

In the [failover case](mongo80/reshard_recovery.py), cause a donor
error and observe the aborted recipient on the original primary
before its local record is removed. Use the
[release failover procedure](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/resharding_failover_during_abort.js#L27-L64)
to elect another member. Require the original operation and a retry
with the same identifier to fail with InternalError. On the new
primary require removal of local participant records and no active
coordinator. A quiesced retry record may remain. Issue the manual
cleanup command through the router. Require success and check that
the original collection UUID, shard key and rows survive. Automatic
recovery precedes the administrative request. Removal of actual
stranded metadata has a [separate precondition](prerequisites.md).

The [internal command page](https://www.mongodb.com/docs/v8.0/reference/command/applyOps/)
describes the purpose of oplog replay. The access probes use the
generic command sentinel `1` without entries. Require failure,
a working connection for the anonymous
caller and the original readable document for the authenticated caller.
Neither probe distinguishes parser rejection from access control.
On a disposable replica primary the [replay model](mongo80/oplog_replay.py)
uses the [release envelope](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/repl/apply_ops.idl#L38-L78).
Only the complete enumerated histories can reach the adapter. Each
history targets one dedicated collection and ends with a sorted read.

* Accept an empty list. For a [version 2 diff](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/administrative/apply_ops/apply_ops1.js#L446-L461),
  apply entries in order and check removal and insertion of fields.
  Check the [attempt count and result vector](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/apply_ops_wc.js#L45-L58).
* For [update replay](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/administrative/apply_ops/apply_ops2.js#L27-L102) compare omission of
  `alwaysUpsert` with explicit true and false. Only the first two
  insert the missing id. All retain the change to the existing id.
* A [unique key conflict](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/apply_ops_errors.js#L18-L55)
  stops the suffix. The failed attempt is counted. Preserve every
  earlier successful insert and report code 11000.
* Reject obsolete preconditions even when empty, a version 3 diff,
  and malformed transaction envelope types. Transactional replay
  and the access grant for supplying UUIDs remain separate questions.
* Compare a malformed string with a false flag or a 64-bit count of
  one on the identical update. The [transaction restrictions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/transaction_ops_disallowed_in_applyOps.js#L83-L105)
  predict rejection even with the correct type. Retain the independent
  ordinary batch interpretation. Verify the original row after each
  rejection, omit the field and require one successful update.

## Candidate shard key measurements

For [candidate key patterns](mongo80/candidate_keys.py), use one
populated collection and its supporting index. The
[release examples](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/shard_key_pattern_test.cpp#L80-L143)
cover scalar, compound and nested paths. Require all 30 malformed
patterns to fail without metric fields. The order value one in
BSON int32, int64 and double must produce the same characteristics
over a complete sample. Check all original rows afterwards. A dollar
prefix is invalid on a root component. The input check recognizes
the nested reference components `$ref`, `$id` and `$db`.

The [collection method](https://www.mongodb.com/docs/v8.0/reference/method/db.collection.analyzeShardKey/)
has a key argument and an options document. The
[command reference](https://www.mongodb.com/docs/v8.0/reference/command/analyzeShardKey/)
also presents method syntax. The `shard-analysis` histories exercise the
method. A pinned shell supplies the translation. No message captured
from the shell enters the model.

The separate [command model](mongo80/analysis_command.py) uses the
[8.0.38 IDL](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/analyze_shard_key_cmd.idl#L292-L354)
and [published option tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/analyze_shard_key/analyze_shard_key_options.js#L18-L72).
Send `{analyzeShardKey: "db.collection", key: {f: 1}, ...options, $db: "admin"}`.
The command accepts top-level boolean `keyCharacteristics` and
`readWriteDistribution` (both default true), an optional positive
`sampleSize` or a `sampleRate` in (0, 1] and a `$readPreference`.
After a string characteristics flag, string rate or zero sample
size, read back every document and fix just that option. Verify
the complete population and repeat the readback.
An explicit primary preference and the direct C driver's
primaryPreferred event are separate checks. A successful simple
command returns the same typed metrics. Never count the C event
or the helper invocation as a raw operation.

Disabling both groups or combining size and rate requires code 72.
A missing namespace on a replica requires 26. An empty collection,
a standalone deployment or an unsupported index with distributions
disabled requires 20. Require a numeric code, nonempty message and
no metric groups on each tested rejection. The namespace and index
tests use [the release fixtures](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/analyze_shard_key/analyze_shard_key_basic.js#L19-L105).

For distributions use a fresh collection with 1,024 distinct identifiers
and no query analyzer. This exceeds the default 100 ranges times 10
samples per range. The read and write distributions each have only a
sample-size document. It has an int64 zero total and int64 zero for
each verb. The read verbs are `find`, `aggregate`, `count` and `distinct`.
The write verbs are `update`, `delete` and `findAndModify`.
This [empty-sample invariant](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/analyze_shard_key/libs/analyze_shard_key_util.js#L264-L308)
also applies when both groups are requested implicitly.
Omit every group that was turned off.

For an indexed key `f` and the unchanged 55 documents `D`, define
`n(v) = |{d ∈ D : d[f] = v}|`. Use either a full sample by size on
the unique identifier or rate one on an ordinary key. Require total
and sampled counts equal to `|D|`, a positive integral mean size,
zero orphans when reported, the index's uniqueness flag, one published
monotonicity category and a distinct count equal to the size of the
support of `n`. Return `k = min(5, |support(n)|)` distinct keys with
the `k` largest frequencies with multiplicity. Each frequency must
also equal its own `n(v)`. The shell checks the top set. The
[release checks](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/analyze_shard_key/libs/analyze_shard_key_util.js#L176-L214)
require nonincreasing frequencies on the wire. Allow any order within
ties. A known monotonicity includes a double correlation between −1
and 1 inclusive. An unknown classification omits the coefficient.

Standalone use, simultaneous size and rate, a zero rate and a rate
above one require server rejection. Reject an absent, sparse or partial
supporting index even when the data all meet its predicate.
Driver startup and transport errors
cannot satisfy a rejection. Re-read all documents in identifier order
after every call. On the wire preserve int32 key values and int64
frequencies, counts and mean size. The shell projection checks numerical
values after serialization. Partial samples and compound candidates
need separate coverage.

For [two-shard analysis](mongo80/analysis_orphans.py), use the
[8.0.38 orphan-count cases](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/analyze_shard_key/num_orphan_docs.js#L53-L166).
Start with five integer identifiers and five distinct indexed candidate
values. Split at zero and synchronously move the nonnegative interval.
Then transfer the row at −5 in one direction and the rows at 5 and 10
in the other. Test both choices of starting owner and both deletion
modes independently for each of these two transfers.

If `a` and `b` indicate deferred deletion on the first and second
donor, require `a + 2b` orphans after both transfers. Check each
donor's configured delay and its own clock around the observations.
Measure each shard's physical documents and bytes, require the correct
ownership breakdown on the router, and check both index catalogs.
The total and sample size include the retained copies. Require five
distinct candidate values with the affected frequencies increased by
one. Both donors retaining copies requires a nonempty interpretation
note. Its text and a threshold for other populations remain unspecified.
A sorted routed read after every analysis must still return exactly
the original five documents.

The [8.0 access control revision](https://www.mongodb.com/docs/v8.0/reference/command/analyzeShardKey/#access-control)
adds `find` on the same collection to `analyzeShardKey` starting at
8.0.40. Use both privileges for Mako as a conservative boundary for
exposing concrete key values. The 8.0.38 reference predates this
requirement. The shell histories have access control disabled and
give no authorization credit for either version.

## Error API selection

The [error API programs](mongo80/client_errors.py) use a fresh direct
client. Leave its initial configuration untouched until the first
[setter call](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client.c#L2501-L2526).
The initial mode is legacy. A successful selection consumes the one
available choice, even if it selects legacy again. Reject unsupported
values with an error log. Preserve the mode and the remaining choice
after rejection. A second selection after success also fails and logs
an error. No setter starts a command.

Use the general command helper to send listIndexes for a reserved
missing collection. Require the original error reply, code 26 and
the query domain in legacy mode or the server domain in version 2.
The [catalog cursor helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L1110-L1129)
has a separate rule for suppressing this error. Check a subsequent
ping on the same client.

Test insert_one separately on a private peer. The script acknowledges
the command and rejects the only item as a duplicate. Require a false
return, code 11000, the original item index, zero insertions and no
insertedId. The [error table](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/errors.rst#L145-L173)
requires the command domain for version 1 and the server domain for
version 2. The [write result fallback](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-command.c#L1060-L1070)
selects the collection domain when no earlier error or override exists
in legacy mode. Two programs with the same input independently check the
public and 2.6.1 domains. Both retain the item and count predicates.

## Direct database calls

The [database helper histories](mongo80/database_api.py) each use one
disposable application database. Create a collection and list the
database by its exact name. Call the
[direct drop helper](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-database.c#L320-L352)
with the default write concern. Require one dropDatabase command,
a true C return and no remaining name in the same filtered listing.

Two [deprecated client helpers](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client.c#L2273-L2344)
also enumerate the full database catalog on each side of a drop.
Drain the cursor returned by `mongoc_client_find_databases` and release
the vector returned by `mongoc_client_get_database_names`. Require
one unfiltered listDatabases against admin per call. Only the names
helper requests `nameOnly`. Each array must have distinct nonempty
names and the expected membership of the controlled database. Require
[size and empty fields](https://www.mongodb.com/docs/v8.0/reference/command/listDatabases/#output)
on every cursor row. Leave unrelated membership and order unspecified.

On a separate private TLS server, use a fresh administrator to
create a local role with read access to one collection. The
[user helpers](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-database.c#L356-L443)
accept either a null roles pointer, a supplied role or an explicit
empty array. Bind a new password for each account in the input pipe.
Require an empty monitored command for createUser. Check the supplied
role and custom data through an administrative
[usersInfo](https://www.mongodb.com/docs/v8.0/reference/command/usersInfo/)
listing. Require exact membership without disclosing credentials.

Reconnect as the reader and attempt to remove the first account.
Require false, a server error with code 13 and unchanged membership.
Reconnect as administrator, remove the first account and verify the
survivor. Add a third account and clear the application database's
users. Check the empty listing and reauthenticate the administrator
on its separate database. No helper in these histories returns a
caller-owned command reply.

## Direct collection calls

The `collection-api` programs use the public functions with explicit
parameters and flags. They share the document and catalog transitions
used by the options variants. Each Boolean call must produce exactly the
specified events and success or error result. The adapter must leave
the reply field absent when the caller has no reply parameter.

| Calls | Required observations |
| --- | --- |
| Insert, update and remove | A duplicate preserves the original row. A subsequent insert succeeds. Check explicit multi and upsert fields for replacement, upsert and increment. Limit one removes a unique match. Limit zero removes all matches. Verify each state in identifier order. |
| Find and modify | Check sorted selection and the projected before image, replacement and upsert after images, a removed document and a null result. Verify all three surviving rows. |
| Command with options | Send the comment with the filtered count. On a router, set a secondary preferred collection default with max staleness and pass no preference to the generic method. Require the default primary command without a read preference field. |
| Rename | Check the admin command with an absent or true dropTarget. The same handle must report its new name and read the original row. A separate read on the old name must be empty. |
| Index models, drop index and drop collection | Free the original keys and options before submitting two models in reverse allocation order. Check generated and explicit names. Destroy both handles and reuse a slot. Check the catalog after creation and each drop. |

The [generic command path](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L419-L446)
specifies preference inheritance. The [index constructor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-collection.c#L2532-L2558)
copies caller inputs. The harness limits ownership to two live models,
rejects invalid slot operations before connection and never calls the
driver with freed objects. These are harness limits. Other flags, index
types and failure paths require their own rules.

## Query statistics access

[The stage reference](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/queryStats/)
marks this interface unsupported. The [access profile](mongo80/query_stats.py)
requires the admin database, a collectionless first stage and both
options for identifier transformation. An account with no roles must
receive Unauthorized. An account granted only `queryStatsRead` on
the cluster must receive Unauthorized when asking for transformed
identifiers. Use a synthetic subtype 8 placeholder in the latter
request. The account with `clusterMonitor` must report both cluster
actions. Check the role catalog and the authenticated connection
independently.

Use `--suite query-stats` for the [ten access decisions](mongo80/query_grants.py).
Each has its own private authenticated deployment. Create one role
with the selected actions or use the indicated built-in role. Verify
the identity and grants on the connection making the request. Include
a constant false match after the stage to suppress all sampled rows.
On admission require a successful C call and a closed empty admin
cursor. On denial require a failed call, code 13 and no cursor.

| Grant | Plain identifiers | Transformed identifiers |
|---|---|---|
| No role | Deny | Deny |
| `queryStatsRead` | Admit | Deny |
| `queryStatsReadTransformed` | Disputed | Disputed |
| Both actions | Admit | Admit |
| `clusterMonitor` | Admit | Admit |

The [stage requirements](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/queryStats/)
require the ordinary action for both forms. The [privilege catalog](https://www.mongodb.com/docs/v8.0/reference/privilege-actions/)
allows both forms with the transformed action alone. For that row,
test denial as the primary prediction and admission independently
against each complete call. A disagreement has no effect on the other
eight checks. The [release monitor example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/auth/lib/commands_lib.js#L6997-L7009)
supplies both positive inputs for the built-in role.

### Sampled query statistics and logs

The separate [sampling programs](mongo80/query_telemetry.py) use a
private standalone with full sampling. Require the feature flag
and both rate settings before running the queries. For repeated
find and aggregate shapes, count results including the zero-row read.
After closing a cursor, count only delivered documents. The distinct
transformation changes identifiers while preserving the shape and
the count distribution. These checks apply to the pinned release of
the unsupported stage.

Use six fresh processes for the [log checks](mongo80/query_logs.py).
The [release example](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/queryStats/query_stats_logging.js#L21-L96)
uses the queryStats component at three verbosity levels. Set and
read back each level. Issue two finds returning one row apiece.
Require exactly one shape for each of the number and string filters.
Check the collection, database, application, literal placeholders
and result counts. Run each level with and without identifier
transformation using the published test key.

| Level | Plain | Transformed |
|---|---|---|
| 0 | No statistics events | No statistics events |
| 1 | Invocation | Invocation with masked key |
| 3 | Invocation | Masked invocation, both outputs, completion |

Require the event sequence in the [global buffer](https://www.mongodb.com/docs/v8.0/reference/command/getLog/)
and the private diagnostic file. Require a complete window with fewer
than 1,024 records. A truncated buffer entry must identify one full
record by its prefix. Verify the [redaction examples](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/queryStats/toggle-logging/)
on complete records. Check the transformed path with the matching type
marker once per shape, in either order. Reject the raw test identifiers,
literal values and test key in statistics events. Report only the kind
of failure. The Atlas configuration workflow remains outside this test.

## Query sampling

[Configuration](mongo80/query_analyzer.py) models the sampler of each
ordinary collection on a one-voter replica or a router with a config
shard. Let `A(ns)` be disabled or full at a positive rate at most 50.
Reject zero and rates above 50. On success, report the new setting and any
previous active setting. A malformed rate or mode preserves the previous
setting. A drop, recreation or rename leaves sampling disabled until
another explicit configuration. Neither the standalone command nor
the standalone listing can succeed.

The [command](https://www.mongodb.com/docs/v8.0/reference/command/configureQueryAnalyzer/)
says to ignore the rate when switching off. Test that claim separately.
The [release configuration suite](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/analyze_shard_key/configure_query_analyzer_basic.js#L53-L92)
requires InvalidOptions for this combination and for read or write
concern. A subsequent valid disable must report the previous rate.
The [stage declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/pipeline/document_source_list_sampled_queries.idl#L36-L47)
accepts extra fields and recognizes `namespace`. Against a known
sample, require that selecting a different collection by `namespace`
excludes the sample. Using only `ns` leaves the sample visible. Check
the example's interpretation of `ns` as an alias independently.

The [timed workload](mongo80/observed_queries.py) fixes the writer and
rate refresh intervals at one second on a private replica. Wait for
`$currentOp` to identify the sampler by namespace and catalog UUID.
The workload uses a single known row. Until a read sample is visible,
the harness may repeat a checked equality find. For a write it may
repeat only an update matching that row and modifying nothing. Every
attempt must meet its ordinary CRUD postconditions. Each loop is one
logical observation in the report. A successful empty listing permits
another attempt. No rule specifies which request gets sampled or
requires a particular number of samples. Lack of a witness within
30 seconds is a workload timeout.

Require distinct sample UUIDs, the same catalog UUID, the original
namespace, command kind, read predicate and a BSON expiry date. Require
nonzero read and write counters and byte counts after both samples
appear. Disabling further sampling leaves the selected sample visible.
For the expiry case, keep its UUID, owner collection and date fixed
while waiting for removal. After removal the member clock must have
reached that date and advanced at least the configured lifetime since
the pre-query reading. The 120-second observation window is a harness
bound. The contract leaves exact rate allocation, multi-member service,
other command bodies and sample survival after a crash open.

## Persistent query settings

[Query settings](https://www.mongodb.com/docs/v8.0/reference/command/setQuerySettings/)
require a replica set or sharded cluster. The contract has positive
histories on a private one-voter set and rejection cases on standalone.
The comment example targets 8.0.4 and later. The
[model](mongo80/query_settings.py) installs one shape at a time.
It binds the opaque hexadecimal query identifier to a representative
command, including its database, and a settings document. Distinguish
this identifier from the plan cache key and shape.

Changing the numeric threshold of the same `find`, `distinct` or
`aggregate` predicate preserves the shape. A change of sort field
does not. [Rejection](https://www.mongodb.com/docs/v8.0/tutorial/operation-rejection-filters/)
blocks a matching read with code 411. An explanation remains available
with the applicable settings. Enabling a blocked query with a nonempty
setting restores reads. Setting only `reject: false` on a rejection-only
entry fails and leaves it in place.

The [inventory](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/querySettings/)
exposes the representative query and settings. Optional debug output
substitutes a numeric type marker in the predicate. A singleton hint
can use a document or list. A matching natural hint overrides the
command hint, including a missing index. Remove the setting by its
bound identifier or by an equivalent shape with different values.
Confirm the former hint has no effect afterward. A restart test
preserves the deployment address and the installed shape identifier,
then repeats recovery after removal. Arbitrary query forms, framework
selection beyond classic, in-flight changes and cross-node propagation
remain open.

## Published CRUD programs

The [extractor](../../../tests/mongodb/contract/published_crud.py) checks
the entity types, ownership of each setup operation and the admissible
profile. It retains [inputs](inventory/crud_programs.jsonl) without
published outcomes, errors or events. The [model](mongo80/crud_programs.py)
creates initial collections, including explicitly empty ones, and applies
setup, client defaults and each operation in order. Rebind database and
collection names injectively and preserve the mapping through readback.
For [writes across databases](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/client-bulkWrite-mixed-namespaces.json),
each namespace has independent rows. Observe every initial collection
after the call, including untouched rows, sorted by primary key. For
output pipelines also observe the destination.

For the four published single-model sorted replacements and updates,
require one command success event. In its
[reply](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_apm_command_succeeded_get_reply.rst)
require numeric success, an integral matched count for `update`, or
zero errors and integral matched and modified counts for `bulkWrite`.
Derive the counts from the selected document and the write transition.
Check the public C result separately. These observations cover one
acknowledged command without retry or split.

## Empty BSON timestamps

The [empty timestamp schedules](mongo80/empty_timestamps.py) distinguish
an explicit zero timestamp from a nonzero value, a generated timestamp
and a zero used as an identifier. For ordinary inserts and replacements
at the top level, omission or false initializes the empty timestamp.
True preserves it. A modifier or pipeline assignment preserves zero for
either choice. Include updates of existing rows and upserts in both
single-operation commands and a bulk. For a returned generated value
bind its exact BSON timestamp and require the same value on readback.
The [time-series example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/bypass_empty_ts_replacement_timeseries.js#L48-L69)
preserves empty metadata and measurement timestamps even with the
option false. Read every stored row after the metadata change.

## Numbered CRUD prose tests

The [numbered inventory](inventory/crud_prose.jsonl) binds each
[public test](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md)
to a range of lines. Where the [C driver registers a test](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-crud.c#L1416-L1519),
it also records both the function and registration. Fourteen C tests
are registered. Re-extraction checks the numbering and the named
callbacks. Compilation requires each linked history to carry the
specified rule and each rule to cite the corresponding section.

| Case | Required observation or limitation |
|---|---|
| 1, 2 | Error details must agree with the succeeded insert event for concern and validation errors. |
| 3, 4 | Put the extra model in a separate batch at the count and byte limits. |
| 5, 21 | Observe both concern errors and retain the insert count across both batches. The shared scenario also checks for absence of a top-level error. |
| 6 | Compare ordered and unordered duplicate errors across batches. |
| 7, 8 | Consume both large upsert results across a continuation, including in a transaction. |
| 9 | Preserve the first page and check cursor cleanup after a continuation error. |
| 10 | Removed from the public suite. Check the two oversized unacknowledged writes only against the pinned C release. |
| 11, 12 | Account for namespace bytes and reject a model that cannot fit an empty batch. |
| 13 | Removed. There is no executable claim. |
| 14 | Check outer explain timing through generic commands. No dedicated C explain helper is assumed. |
| 15 | Preserve unacknowledged write concern and operation identity across split commands. |
| 16 | Check the generated identifier before other fields on single, client bulk and collection bulk inserts. |
| 17 | Test the two dotted database paths. Four embedded NUL inputs cannot cross the C string boundary. BSON checks remain separate. |
| 18, 20 | Check top-level errors after earlier successes and after earlier write errors. |
| 19 | The C append call validates the replacement eagerly. A later size error tests partial results separately. Neither substitutes for the delayed invalid replacement. |
| 22, 23 | Check that top-level errors stop subsequent batches or continuations for both ordering modes. |

The 18 `scenario` entries identify the published behavior under
test. A scenario can still disagree with its prediction. Resolve
every link against that revision's history and execution report.
The other five dispositions keep their limitations even on a
successful execution. The two focused selections use 24 ordinary
histories plus replica setup and nine fault histories. Each shared
history runs once. The selections grant no additional unified test credit.

```sh
for suite in crud-prose crud-prose-faults
do
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline --suite "$suite"
done
```

## Multi-namespace writes

For [bulkWrite](mongo80/bulk.py), let D be a vector of collections indexed
by the ordered namespace table. Each operation i modifies only its selected
D[j]. Accumulate six int32 counters for errors, inserts, matches, changes,
upserts and deletions. A newly inserted upsert increments only the upsert
counter. A matched no-op increments only the match counter. In ordered
execution, keep the successful prefix and stop on the first failure.
Unordered histories use independent targets. For point upserts, require
distinct pairs of namespace and integer identifier.

The cursor retains original operation indexes. Filtering to errors leaves
the counters and committed state unchanged. Check paginated ordered
results across the initial batch and continuation. Check unordered results
as a multiset. Finally, read back every namespace.

The [bulkWrite table](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/)
labels writeConcern as a string. Its linked [write concern specification](https://www.mongodb.com/docs/v8.0/reference/write-concern/#write-concern-specification)
defines a document. The [C bulk implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulkwrite.c#L1677-L1690)
uses the [standard BSON document encoder](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L318-L330).
Rule `bulk.concern` checks the document `{w: "majority"}` and keeps
the source label in the field ledger.

For an inserting upsert, the [manual](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/)
describes per-item `n` in terms of affected documents. The
[driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L780-L805)
describes matches. The [C parser](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulkwrite.c#L1463-L1499)
passes `n` to the per-item `matchedCount`. The published
[8.0 upsert test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/client-bulkWrite-update-options.json#L766-L830)
requires one for each individual upsert and zero aggregate matches.
Adopt that interpretation for single updates. For
[multi updates with upsert](mongo80/bulk_upserts.py), combine the
[updateMany option](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L96-L143)
with the [inserting upsert example](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/write/bulk/bulk_write_update_cursor.js#L117-L134).
Let M be the matching set before an operation and C the subset changed.
For nonempty M the item contributes (|M|, |C|, 0) to the batch match,
change and upsert totals. The item reports |M| and |C| and omits
`upserted`. For empty M insert a single row using an equality key.
Contribute (0, 0, 1) and report one affected row, zero changes and its
key. Reuse a key across namespaces and check mixed hits and misses,
then repeats, ordered continuations and suppressed successes. Read
both collections after each batch. Generated upsert identifiers and
live encrypted client bulks remain separate questions.

The [C bulk transition](mongo80/bulk_client.py) compiles a list of public
models to operations with a first-use namespace table. Its defaults are
ordered execution and summary results. Set `errorsOnly = !verboseResults`.
For acknowledged writes let S be the set of indexes with a successful
item outcome. Return a result exactly when S is nonempty. A verbose result
partitions S into three maps keyed by the original decimal index.
Replacement writes contribute to the update map. A summary omits all three.
Write errors populate an independent exception map. A partial success
produces both a result and an exception. The [C adapter](../../../tests/mongodb/contract/driver_bulk.c)
observes the return structure using public getters.

#### Splitting unencrypted client bulk writes by size

The [message model](mongo80/bulk_sizes.py) uses the
[driver batching rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L657-L727).
Charge 1,000 reserved bytes, the BSON command body with both boolean
options, each operation document and each distinct namespace document
in the current message. Document sequences have no array indexes.
On this profile the sum may equal 48,000,000 bytes. Split before the
first excess. Restart the namespace table in first-use order, preserving
the original input indexes in the caller's detailed results.

The [2.6.1 guard](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulkwrite.c#L1754-L1833)
counts accumulated operation bytes and the candidate's new namespace
entry. Check that reading independently. Use three inserts into A, B, B,
each document below 16 MiB. At the public budget require one event.
One byte above it the specification predicts two and the C guard predicts
one. At 512 bytes above it both require two with B reindexed to zero.
Check each monitored payload, merged counts, verbose indexes or summary
omissions and the stored identifier sets. These are client batching
thresholds within the protocol envelope. No oversized document is needed.

For [case 12](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L563-L608)
the first operation cannot fit in an empty message. The [caller](mongo80/bulk_oversize.py)
supplies either a document field or a namespace suffix of 48,000,000
ASCII bytes. Require a local invalid argument, zero command starts,
no server error document, no result and no item errors. Check an
empty control collection, insert a small valid row on the same client
and read it back. A dedicated input type keeps these client arguments
separate from the bounded text used in wire requests.

[Case 19](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L759-L799)
assumes a driver can discover an invalid replacement while executing
the second batch. The C [builder](mongo80/bulk_handles.py) validates
that replacement at append time. Check that it accepts the first
100,000 inserts, rejects the replacement with a leading dollar key
and leaves the collection empty when the caller destroys the builder.
The exact delayed replacement case is unavailable through this API.
Exercise a separate late error by appending either overlong input from
case 12 after a full prefix. Require one monitored write, a local
argument error, no server or individual write errors and a partial
insert count of 100,000. Count those rows independently.

[Case 4](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L96-L135)
and case 15 use [three inserts](mongo80/bulk_payload.py) with fields 500 bytes
short of the 16 MiB BSON limit. Precreate the collection, require
two operations then one, the same monitored operation ID in both
messages and a generated ObjectId first in each document. An
acknowledged call reports three inserts. With
[unacknowledged writes](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L628-L669)
require unordered execution, `w:0` in each command, a false
acknowledgment flag, no exception and no result object. An explicit
countDocuments on the same standalone connection must return three
in both cases.

The [driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L946-L954)
removed the explicit size check for unacknowledged writes. Keep
[libmongoc 2.6.1's case 10](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-crud.c#L882-L951)
as a separate release requirement. For the [C size guard](mongo80/bulk_silent.py)
the generated ObjectId costs 17 bytes and an explicit int32 key
costs nine. Exactly 16 MiB of BSON must fit. Check the stored field's
byte count. With one extra byte or the original overlong input,
require no command, a diagnostic naming both sizes, no result and
an unchanged collection. Check insert and replacement separately.

[Case 11](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L383-L562)
isolates the namespace charge. The [two requests](mongo80/bulk_namespace.py)
use separate seven-byte names for the first collection to keep
readbacks independent. The 1,000-byte allowance, 43-byte command,
21-byte namespace and last 58-byte insert leave 47,998,878 bytes for
the first three operations. Reuse of the namespace fits exactly.
Adding a second 217-byte entry pushes the last operation into a
new message. Check that its local index resets to zero, both
operation IDs agree, four inserts succeed and each destination
has the expected number of documents.

[Case 16](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L670-L681)
checks [generated identifiers](mongo80/generated_ids.py) at command
start. Use two user fields in nonalphabetic order. Require the first
field to be a BSON ObjectId named `_id` followed by those two fields
in their original order. Inspect `documents[0]` for insertOne and
both collection bulk append APIs, and `ops[0].document` for client
bulkWrite. The insertOne result and verbose client bulk map each
report the corresponding identifier. For all four calls find the
row by its original fields and compare its identifier with the
monitored one.

The [first two prose tests](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L13-L67)
check [error details](mongo80/insert_details.py). For a numeric value
in a string field, require a command success with a code 121 item
error. Bind the complete `errInfo` at that event, including the row
identifier and failing operator. The C call fails and its write
error array must preserve that document. Find no row, then successfully
insert a string using the same key. On a separate private test server
inject a single code 100 write concern error. Check its specified
concern, timeout and provenance in both the event and the C reply.
Require a failed call with a positive insert count. Disable the fault
and read back that row.

[Case 14](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L612-L627)
uses the generic command interface documented for the C driver's
[find explanation](mongo80/explain.py). Create the collection in
`explain-test`, then issue the specified equality through simple
client, database and collection commands. Repeat using database
and collection command options and the collection read-command
options. Each started event must carry `maxTimeMS` of 2,000 on
the outer explain. Its nested find has only the collection and
filter. Check the planner namespace and zero returned rows under
default verbosity. These are six command paths through the C API.

[Case 17](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L682-L703)
separates [database and collection names](mongo80/name_validation.py).
For the database `foo.bar` and collection `coll`, both client and
database collection getters return handles. Require an invalid
namespace error before dispatch on insert. A count in `foo` must
find no documents in `bar.coll` after each attempt. Using that
dotted collection name directly is legal. Check an insert and
read on each path and a final count of two.

The [C test](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-crud.c#L1283-L1295)
identifies four further inputs with an embedded NUL. The collection
getters and bulk append functions receive null-terminated names.
Those four complete inputs cannot reach these entry points, so
they receive no C validation credit.

For the [key vault namespace](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-ns-validation.c#L295-L332),
check that assigning `keyvault.bad` and `datakeys` succeeds on
the option handle. Require a namespace error at construction
of explicit client encryption or at enablement on the client.
Also check [pooled enablement](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/src/mongoc/mongoc-client-side-encryption.c#L2450-L2495).
Use the published local test value and a private replica.
The [five programs](mongo80/vault_names.py) require zero
application command events. The client and pool cases each
run once with query analysis bypassed and once with automatic
encryption bypassed. Use `--suite vault-names` to isolate them.

The [C namespace tests](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-ns-validation.c#L36-L186)
also specify error timing. Record the database and collection
getters and query five cursors with `mongoc_cursor_error` before
any call to `next`. For `db.bad`, find, both aggregate forms and
both listing helpers must already report a namespace error.
A dotted collection under `db` must yield a clean find cursor.
With a live standalone, check client and database ping, insert,
drop and the error on the newly constructed collection stream.
Check the destination database on rename and the legacy GridFS
getter separately. These [thirteen calls](mongo80/name_calls.py)
must produce zero started commands. A name error on a cursor
observed only after fetching a batch would fail the requirement.

The [GridFS test](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-mongoc-ns-validation.c#L189-L211)
uses a BSON option with an explicit byte length. Require an invalid
namespace for a six-byte bucket name containing a NUL and allow
`fs.dotted`. Separately check libmongoc 2.6.1's 128-byte buffer.
The `.chunks` suffix and terminator consume eight bytes. A prefix
of 121 bytes is an invalid argument. At 120 bytes, check the full
prefix in a find against the files collection. Exercise the boundary
with ASCII and multibyte UTF-8 names.

The [8.0.38 command tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/commands_namespace_parsing.js#L25-L70)
exercise length-bearing BSON strings directly. For each
[namespace position](mongo80/namespace_errors.py) send an empty
string, a single NUL and `a` followed by NUL and `b`. Populate
`a` first. Require code 73 or 26 and verify its original contents
after each rejection. Cover five read and cursor commands, four
write commands, inline aggregate explain and six nested explain
forms. Repeat in separate databases with the C simple command API.
The event must preserve the complete string. Bind the server code
and require that exact integer in the C error.

Extend that [rejection matrix](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/commands_namespace_parsing.js#L189-L333)
to cache commands, collection and index catalog operations, dataSize,
both operands of a capped copy and rename, cleanupOrphaned, output
stages and map-reduce input and output. Fully qualified operands
include the database of the populated collection. Use the admin
database for rename and cleanup commands. For `filemd5.root`, test
the two strings containing NUL and require code 73 specifically.

On the [single-shard router](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/commands_namespace_parsing.js#L207-L250),
repeat the 39 shared namespace positions on both paths. Exclude
the two capped copy positions, compact, reIndex and cleanupOrphaned
as in the release fixture. Check seven more admin commands. Use
fully qualified names for mergeChunks, shardCollection and split.
Use the unqualified forms from the published cases for enableSharding,
moveChunk, movePrimary and updateZoneKeyRange. Keep the same error
codes and data checks. The private server test command godinsert is
outside this public command inventory.

The [split error schedules](mongo80/bulk_split_errors.py) combine the
[driver prose cases](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L181-L234)
with two size batches of two inserts. Seed duplicate keys at original
indexes zero, one, two, or both one and two. A batch already sent is
fully visible in monitoring even if ordered execution stops at its first
operation. Stop subsequent batches on ordered failure. Otherwise merge
all errors and successful inserts, using global indexes in both maps.

The first error at global index two starts the second batch. The
[offset calculation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulkwrite.c#L1405-L1455)
puts that error under key two but stores zero as the first error index.
The [partial result guard](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulkwrite.c#L1988-L2007)
therefore predicts no result in ordered mode. Check it alongside the
merged prediction of two successes for summary and verbose output.
Both require the same error and identical stored keys.

#### Splitting client bulk writes by operation count

Run [CRUD prose test 3](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L68-L95)
and an exact-limit control. The [two inputs](mongo80/bulk_counts.py)
are frozen before connecting. Check the limits advertised by `hello`
against the standalone profile. Repeat a single insert model on one C
bulk handle 100,000 or 100,001 times. Its input document has just
`a = "b"`. The driver supplies a leading ObjectId for each document.
Check every operation in the monitored sequence with a compact
predicate. Require one full command at the limit and one additional
single-operation command above it. Both commands must carry the same
[operation ID](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/command-logging-and-monitoring.md#L83-L87).
Require the merged int64 insert total with no detail maps or exception,
then count the rows with the supplied field using a separate command.

#### Large bulk results and continuation

Follow [CRUD prose tests 7 and 8](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L236-L316)
with [two inserting upserts](mongo80/bulk_pages.py). Each identifier
is half the 16 MiB document limit, so the two verbose results cannot
share a page. Bind the cursor ID in the successful bulk reply. Require
the monitored getMore to use that ID on `admin.$cmd.bulkWrite` and
the continuation to exhaust the cursor. Check item zero on the first
page, item one on the second and both complete identifiers in the C
result. Under a transaction the same session and transaction number
must cover both commands. Only the opener starts the transaction.

Count the two keys individually after standalone success, commit and
abort. Use an isolated one-member replica with 1 GiB of WiredTiger cache
for each large transaction. This provides room for the large index keys
and the transaction's writes. A [cache pressure abort](https://www.mongodb.com/docs/v8.0/core/transactions-production-consideration/#wiredtiger-cache)
is a different outcome from a successful commit.

#### Top-level errors in client bulk writes

Run the [prose controls](mongo80/bulk_faults.py) on private test
servers. Install one published command failure and verify its entry
count and removal. [Cases 9](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L318-L369)
and [23](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L969-L1028)
fail the first continuation of two or three large upserts. Require
the top-level code, a single getMore, a successful killCursors
using the same cursor and a partial result. Its totals include every
write but its verbose map contains only the first page. In unordered
mode permit any first item, requiring the map to agree with the
monitored item by index and complete identifier. Count each affected
document after cleanup.

[Case 22](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L924-L967)
fails the opening command with error 2 before any result. Require
one monitored 100,000-operation command, no second batch, no result,
no item errors and an empty collection for either ordering choice.

After one successful 100,000-operation message, [case 18](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L704-L757)
rejects the one remaining insert at command level with code 8. Check
both starts, the successful first reply, the partial insert total,
empty item and concern error maps and the stored prefix.

The combined [case 5](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L136-L179)
and [case 21](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L859-L923)
control injects a write concern error into each successful reply.
Require both batches to run, a merged int64 count and a stored count of
100,001, and distinct concern entries zero and one with the supplied
code and message. Exclude any top-level or individual error. Both
histories run with retryable writes off.

For the [duplicate index schedules](mongo80/bulk_duplicates.py),
check each operation and each error key without expanding 100,001
copies in the exported contract. In [prose case 6](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L181-L234)
one row already has the requested key. Ordered execution reports
only index zero and sends no later batch. Unordered execution reports
every index from zero to 100,000, including the last single-operation
batch. Require code 11000, a details document and a string message
for each item. Allow shortened diagnostics on a large result and
require at least one nonempty message. Accept an intervening getMore
for the first error cursor. Check both modes leave just the seed.

[Case 20](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L801-L857)
starts empty. Execute the first 100,000 inserts unordered, then
fail the last command. Require exactly one success and 99,999
distinct duplicate errors in the first command's index range.
Do not prescribe which insert wins. Check both the top-level error
and the merged result before counting the stored key.

#### Client bulk handle lifetime

The [handle model](mongo80/bulk_handles.py) expands a bulk into
individual C calls. Initialize the builder with a client or attach
one before submitting. Option setters retain their own copy. Bind
per-model options on append. Releasing those options leaves the
queued write intact. A nonoperator update or an operator replacement
fails at append and consumes no operation index. Missing client and
empty list fail locally at execution. These failures precede server
selection and leave acknowledgement and server identity unavailable.

On a live client, select one endpoint and bind its opaque ID. Supply
that ID to the command options. For the replica group bind the explicit
session ID independently. Use the existing bulk transition to derive
the submitted command and post-state. On the original builder,
[after execution](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_bulkwrite_execute.rst#L17-L19)
allow acknowledgement and server queries followed by destruction.
Destroy the options and builder before reading the
[independent return handles](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_bulkwritereturn_t.rst#L19-L29).
For summary results the three map accessors return null. Verbose
results preserve the original indexes, including after a rejected
append. A duplicate write surfaces in the write error map. A local
argument error surfaces at the top level. Neither case supplies a
command failure reply in this profile. Destroy each returned handle
once, then check collection contents. These histories cover small
acknowledged calls, with no retry or batch split.

#### Collection bulk commands

The [collection builder](mongo80/collection_bulk.py) takes one
namespace and one write concern. Bind them through the collection
or the setters intended for language bindings. A missing client,
database, collection or an empty list prevents dispatch and leaves
an empty reply. Conflicting delete limits and update multiplicity
fail on append, leaving the queue unchanged. Require command-wide
options before the first append.

For the small acknowledged examples, partition the queue into
maximal adjacent runs of insert, update or delete operations.
Replacements belong to the update run. A change of operation
starts a new command, even if a previous run used the same type.
The [execution loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-bulk-operation.c#L757-L810)
uses the selected endpoint and supplied session throughout.
Carry `let` only for updates and deletes and check the comment
on every group. Apply each command through the ordinary write rules.

Offset each error and upsert index by the number of models in prior
runs. Subtract upserts from the matched count. A duplicate stops an
ordered bulk. In the unordered case include later successful writes
and continue through later groups. Check the zero return on error,
the retained server id, and the first error code. Successful calls
return the server id. Always require a write error array. This
profile excludes retries, size splits, concern errors and transactions.

The [published inputs](inventory/collection_batches.jsonl) start
from the C driver's unified JSON files. Rebind each collection to
a private namespace, preserving documents, request order and all
options. Retain each primary index hint in the submitted command.
Apply the selected write through the existing document model.
Check the resulting rows in ascending `_id` order. During source
extraction [audit the predictions](../../../tests/mongodb/contract/published_bulk.py)
against the constrained command fields, count fields and final
documents. For a sorted [update](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/bulkWrite-updateOne-sort.json#L85-L138)
or [replacement](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/bulkWrite-replaceOne-sort.json#L82-L130),
require one started command and one success callback. Match the
callback's command name, `ok`, `n` and `nModified` to the modeled
write. Check the collection bulk summary independently.

In the [unsorted array example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/bulkWrite-arrayFilters.json#L64-L171)
both documents match the empty filter. Collection order is
[unspecified](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/fact-sort-consistency.rst#L1-L4).
Compute both choices before connecting. Each has one matched
document. Only the first input contains an eligible array element.
Its branch requires one modification and a changed element. The
other branch requires zero modifications and unchanged data. The
write summary and readback must pick the same branch. The branch
index is private to the checker and never enters an operation.
Exactly one permitted branch must satisfy the published example.
Check both branches during extraction. The [additional predicates](README.md#exact-published-examples)
require the count summary and final state of the branch that
selects the lower identifier. Check each on the actual C observation
after the API predicate. A consistent selection of the other
document satisfies the API and differs from the example. A mixed
selection always violates the API.

#### Bulk options

Apply each item's array filters, collation and primary index hint to
that operation alone. The [8.0 command table](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/)
labels hint as a document. The [method reference](https://www.mongodb.com/docs/v8.0/reference/method/Mongo.bulkWrite/)
also allows a string. The command's comment description and
[driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L304-L310)
allow BSON values despite the string label. Keep both extracted labels
and their source-backed type refinements. The table omits per-item
`sort`. Apply the [update sort rule](https://www.mongodb.com/docs/v8.0/reference/command/update/)
to single updates and replacements based on the [driver model](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L93-L100)
and published 8.0 examples. Audit their started fields, selected
success-reply counts and final documents separately.

Command `let` scopes integer variables for filter expressions and update
pipelines. Test per-update `constants` on adjacent pipelines without a
command binding. The validation bypass applies only to the current bulk
request. An invalid insert or update with validation active contributes
one indexed error and leaves that document unchanged. For ordered writes
keep the successful prefix and skip the remaining operations. The C
client inherits its configured concern except where an explicit override
applies to one bulk call. Explicit false on validation bypass is observable
in the command-started event.

## Database profiler

The [model](mongo80/profiling.py) stores the level and optional filter
per database, and the threshold and sampling fraction per process.
Each successful [profile](https://www.mongodb.com/docs/v8.0/reference/command/profile/)
call returns the previous settings. A previous filter implies a filter
and explanatory note in that reply. The
[release filter checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/profile_filter.js#L17-L45)
also require a note on installation. Check for a note naming the
filter and both sampling controls when a filter argument is supplied,
even if the previous filter was absent. Preserve that absence. Test
the more restrictive note prediction separately. Accept explicit
and shorthand equality on the operation type. The literal `"unset"`
clears the filter. Reject null and check the previous settings again.
Validate both endpoints of the unit interval for sampling and require
out-of-range errors to leave the settings intact.

Use `profile: -1` to read without changing any level or option.
Level 3 is outside the listed states. Require an error or a complete
description of the intact previous settings. After either result verify
that the state is unchanged. Repeat at a nonzero level with a filter.
Report rejection as a separate comparison.

Enabling profiling creates a capped `system.profile`. Probe reads of
one namespace before and after disabling the profiler. When level 1
has a filter, its predicate alone determines capture. When sampling
is zero and no filter exists, capture no reads. Level 2 captures each
read even with a nonmatching filter. Project just namespace and
operation from the [profiler records](https://www.mongodb.com/docs/v8.0/reference/database-profiler/).
In addition to the full histories, independent storage histories check
the same transitions and resulting records without requiring the
settings metadata during setup. Rate distributions, lock timing,
the diagnostic log, truncation and profiling overhead remain open.

## Read-only diagnostics

The [diagnostic model](mongo80/diagnostics.py) uses fresh standalone
connections. Exercise each command over OP_MSG and with [the C client's
simple command call](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_client_command_simple.rst).
Check the selected database, command monitoring fields, boolean success
and the returned BSON document. On an unauthenticated connection, request
privileges and then omit the flag. Require no authenticated users or roles
and enforce the privilege list shape only when explicitly requested.

For [connPoolStats](https://www.mongodb.com/docs/v8.0/reference/command/connPoolStats/)
require host and pool documents plus selected nonnegative counters.
The manual limits meaningful pool details to sharded deployments
and warns that counters are gathered without locking. Do not require
exact values or sums across sampling points on a standalone instance.

Require an 8.0 [build summary](https://www.mongodb.com/docs/v8.0/reference/command/buildInfo/)
whose version string agrees with the numeric patch in the four-part
version array. Allow build-specific suffixes, engine choices and library
metadata. Require the 16 MiB BSON document limit. The [command listing](https://www.mongodb.com/docs/v8.0/reference/command/listCommands/)
must advertise a core set as names or keys in a single list or document.
The manual leaves its field name and descriptors open.

The [release test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/list_commands.js#L4-L45)
adds a [command directory](mongo80/command_directory.py) check. Require a
`commands` document with names in ascending order. Every entry is a
descriptor document. Check help text and boolean `secondaryOk`, `adminOnly`
and `requiresAuth` fields on `hello` and `isMaster`. Neither greeting nor
`listCommands` requires authentication. Inserting a document does.
Require `ping` and the [published version arrays](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/version_api_list_commands_verification.js#L10-L16)
for `find` and `serverStatus`. Exclude the three removed command names
and `configureFailPoint` on ordinary deployments. Test admin and an
ordinary database on a standalone, replica member and router. The names
beyond the specified set remain deployment dependent.

On a standalone, replica set and [protected router](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/auth/listcommands_preauth_sharded_cluster.js#L1-L10)
follow the [local exception sequence](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/auth/listcommands_preauth_base.js#L1-L17).
Give each connection history a new private deployment. The router uses
a dedicated config member with no application data. Only initiation and
the primary check address that member directly.
With TLS and no login, list databases and commands. Create the first
local administrator with a disposable password. The connection still
has no authenticated users or roles. Listing databases now requires
authorization. Between two such denials the command directory remains
readable. Repeat separately through libmongoc. The first-user command
must be redacted in the monitoring event.

For both protected and ordinary listings check the [C driver's command
assembly](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L765-L799).
On a direct replica connection a generic simple command includes
`$readPreference` with mode `primaryPreferred` in its started event.
The standalone and discovered router events omit that field.

Run [hostInfo](https://www.mongodb.com/docs/v8.0/reference/command/hostInfo/)
and getCmdLineOpts on admin. On the pinned Linux deployment require
the [OS name and version](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/hostinfo.js#L21-L33),
an extra-information document and both memory fields with the
[declared BSON widths](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/commands/generic_servers.idl#L59-L92).
Require a nonempty argument list and a parsed options document. Host values
and launch flags vary. The manual directs the caller to admin. The
[release authorization tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/lib/commands_lib.js#L5208-L5226)
also exercise ordinary databases with the same privilege. On the
unrestricted standalone require the complete host summary on an
ordinary database and again on admin. Test the rejection reading separately.

For [collection and database statistics](mongo80/statistics.py) calculate
logical bytes independently from the [libbson encoding](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libbson/src/bson/bson.c#L1553-L1589).
The document contributes five bytes plus one type byte, a terminated key
and a value per element. The domain here includes int32 and UTF-8 strings.
Use quiescent nonempty collections, known identifiers and divisible sizes.
Check counts, index names, logical bytes and average bytes after changes.
The [collStats scale description](https://www.mongodb.com/docs/v8.0/reference/command/collStats/)
accepts a fraction despite the int label and uses its integer part.
Scale logical bytes and preserve the average. At scale one, check sums
of allocated sizes within the same reply. For dbStats require the free
space fields only when requested. Allocation and compression are local
to the storage engine.

The [range model](mongo80/range_size.py) selects records at or above
the lower key and below the upper key. Use exact encoded bytes or
multiply the collection-wide average by the match count for an
[estimate](https://www.mongodb.com/docs/v8.0/reference/command/dataSize/).
Use the [8.0 reply declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/db/dbcommands.idl#L37-L58)
to require `size`, `numObjects` and nonnegative `millis`. Check inferred
and explicit index keys. Reject missing indexes, unpaired bounds and
scalar endpoints. Include the first record that takes the total above
a positive object or byte limit. Require `maxReached` there and check an
unlimited read afterwards.

The [storage cases](mongo80/storage_statistics.py) select numeric
WiredTiger statistics, retaining cache counters while suppressing the
creation string and metadata. Verify totals for both verbosity choices
and waiting policies with no competing lock. Reject a bad validation
level before repeating the same request with strict validation.
Exercise the lock dump
switch as a command option only. On a time series, inspect the mixed
schema flag through the internal bucket catalog before enabling it,
with it enabled and after clearing it. Read the logical measurements and
check the public collection options at every stage.

The [database checksum model](mongo80/database_hash.py) works within
one immutable catalog. Match each collection to its listCollections
UUID and preserve each checksum for unchanged input. The [dbHash
examples](https://www.mongodb.com/docs/v8.0/reference/command/dbHash/)
constrain selection by name and the empty-input value. This profile
does not compute the checksum algorithm or use another database's digest.

For [top](https://www.mongodb.com/docs/v8.0/reference/command/top/)
take a baseline on two initialized collections. The [usage model](mongo80/usage.py)
checks successive count increments in the operation category, its lock
category and the total. Times for affected categories may stay constant
or increase. All other observed counts and times remain fixed. These
histories use single-document writes and single-batch reads in an
isolated process. They exclude background traffic to the measured collections.

### Status sections on a data-bearing server

The [section selection examples](https://www.mongodb.com/docs/v8.0/reference/command/serverStatus/)
use one request at a time. Preserve the running process identifier,
process label, host and version across the sequence. Require usable
uptime and date types. Product labels and the precise service field
encoding remain outside the claim. Mako reports its own identity.

Ordinary responses include lock and metric documents. A standalone
omits replica details. A writable single member identifies its actual
host, set and primary. Check simultaneous exclusion of these sections.
From 8.0.22 the `none` option disables optional sections before
individual inclusions. Check the empty selection, locks alone and
replica details alone. Require restoration of defaults afterward.

The nested metric projection removes the planner histograms and
preserves six nonnegative int64 counters. In ordinary replies check
the six named histograms, each with at least two buckets beginning
at zero and int64 counts and lower bounds. Exact bin boundaries,
planner algorithms, counter increments and other diagnostic sections
need separate evidence. The C command API repeats the standalone
sequence and checks each request document.

### Explaining an operation

The [explain model](mongo80/explain.py) takes a seeded collection S
and a supported inner operation A. Compute A(S) on a private copy.
The post-state of `explain(A)` remains S. For a write, require a real
difference between the hypothetical post-state and S, then read all of
S in key order. Exercise multi-update, upsert, multi-delete and both
update and removal through findAndModify.

Use the [command's verbosity rules](https://www.mongodb.com/docs/v8.0/reference/command/explain/)
on a single unsharded collection. Require a planner for the selected
namespace. Accept either a direct root stage or a nested query plan.
Planner-only mode omits execution statistics. Completed reads report
the number returned after filtering, skip and limit. Documents and
keys examined have separate nonnegative counts. Only allPlansExecution,
the command default, may include statistics for candidate trials.
Require such information when rejected plans are reported.

The [documented fields](https://www.mongodb.com/docs/v8.0/reference/explain-results/)
can vary between execution engines. This model checks selected 8.0
categories, including when using Stable API v1. It leaves plan choices,
exact stage names, elapsed time, hash values and internal fields open.
For the [C driver example](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/doc/mongoc_collection_find_with_opts.rst#L163-L176),
invoke `mongoc_collection_command_simple` and verify that the collection's
read concern is absent on the wire.

An [aggregation explanation](https://www.mongodb.com/docs/v8.0/reference/explain-results/#aggregation-explain-output)
can have two shapes. A fully optimized pipeline has a top-level query
planner with `optimizedPipeline: true` and no stages array. For the
selected ordinary collection pipelines, the other shape has a nonempty
array starting with a `$cursor` stage. Check planner and statistics
inside that stage. The leading match and scalar unwind in these cases
preserve the filtered cardinality. The boolean `aggregate.explain`
option allows omission of the cursor request. Explicit false returns
rows in the ordinary profile. Under strict v1 the field itself is banned.

For a terminal `$out` or `$merge`, follow the
[release explanation tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/explain_writing_aggs.js#L21-L77).
Require the cursor plan followed by the normalized destination stage.
Inspect the cursor statistics for both execution modes and the command
default. Check the source and an existing destination containing both
overlapping and unrelated identifiers after each explanation. For
`$out` also verify an absent destination stays absent. Independently
test the [documented prohibition](https://www.mongodb.com/docs/v8.0/reference/command/explain/#restrictions)
for `$out`. Sharded plans, plan cache effects, general pipeline
cardinalities and write-specific counters remain open.

## Runtime server parameters

The [settings model](mongo80/settings.py) starts a standalone process
without overrides. Read documented defaults, keep the current value
per parameter and check both simple and detailed [getParameter](https://www.mongodb.com/docs/v8.0/reference/command/getParameter/)
forms. The string name is a dynamic request field. Its marker is ignored.
An acknowledged [setParameter](https://www.mongodb.com/docs/v8.0/reference/command/setParameter/)
changes later reads. A strict API request or a lifetime below one
second fails and leaves state intact. Restart without an override to
return to the default.

The wildcard and `allParameters` selectors must include the documented
defaults for logLevel, allowDiskUseByDefault, transactionLifetimeLimitSeconds
and localLogicalSessionTimeoutMinutes. Check those four entries only.
The [8.0 setAt filter](https://www.mongodb.com/docs/v8.0/reference/command/getParameter/)
includes the first three at both startup and runtime. The last is
startup-only and must disappear from runtime results.

The [configured profile](mongo80/configured.py) starts a separate
standalone process with explicit disk, scan and nested verbosity
settings. Derive the command-line arguments and initial state from the
same fixed input. Verify detailed reads and scan eligibility. Change
all three settings at runtime. Reopen persistent targets with the
original arguments. Overrides from the command line apply again,
and components changed only at runtime return to their defaults.

The [logging model](mongo80/logging.py) reads the [recent event
buffers](https://www.mongodb.com/docs/v8.0/reference/command/getLog/).
Require at most 1,024 records, a cumulative count per buffer and
valid structured fields on complete messages. Allow a long record to
be truncated. Log text and attributes carry no compatibility credit
and stay out of failure reports. The obsolete rs selector must fail.

For [verbosity settings](https://www.mongodb.com/docs/v8.0/reference/log-messages/#verbosity-levels)
use a global value from zero through five. A component's stored
value of minus one selects its parent. The top-level verbosity and
logLevel refer to the same default. A partial update leaves other
overrides intact. Check the command, query, storage and journal settings
in a single process. Exact log volume, particular diagnostic messages
and service-specific fields remain unspecified.

With [notablescan](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.notablescan)
enabled, require an error for a simple equality predicate on a field
without an index. Allow the unfiltered read and the primary-key read.
Adding a secondary index permits the query, removing it blocks the
query again and disabling the setting restores the scan. The separate
capped example confirms the collection type, active setting and unfiltered
read. Require error 291 for the filtered scan and reject a
[filtered tailable cursor](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/notablescan_capped.js#L20-L36).
Verify the indexed lookup and restore the parameter before retrying
the filtered scan. Test the manual's capped exemption on the blocked
request independently. Clustered and complex plans remain open.

## Backup locks and visibility

The [internal diagnostics](mongo80/internal_info.py) check
[`lockInfo`](https://www.mongodb.com/docs/v8.0/reference/command/lockInfo/)
on admin. Require the array of resources with both granted and
pending arrays, and validate every lock record. During the backup
lock interval require at least one grant on some resource. After
release, unrelated grants may still exist. Check each
[resource and mode](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthroughWithMongod/coll_mod_takes_collection_x_lock.js#L25-L38)
and both scheduling flags. A conversion target, if supplied, must
be a valid mode or the `NONE` sentinel. Score the complete output
example with a required `convertMode` separately. Require successful
admin access on a router between two router identity checks. The
[release parity suite](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/mongos_unsharded_commands_interface_parity_with_replica_set.js#L307-L315)
[asserts success](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/mongos_unsharded_commands_interface_parity_with_replica_set.js#L389-L396)
on [both endpoints](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/mongos_unsharded_commands_interface_parity_with_replica_set.js#L451-L468).
Score the manual's endpoint restriction independently.

The [command index](https://www.mongodb.com/docs/v8.0/reference/command/)
defines `whatsmyuri` as an internal client diagnostic. Use the
conventional value one, require success and a nonempty payload beyond
status and clock metadata. No field name, address encoding or port
semantics are specified here. These checks include generic C calls.
Keep both commands classified as internal.

In a private [backup history](mongo80/locks.py) the lock depth starts
at zero. [`fsync` with lock enabled](https://www.mongodb.com/docs/v8.0/reference/command/fsync/)
increments it. [`fsyncUnlock`](https://www.mongodb.com/docs/v8.0/reference/command/fsyncUnlock/)
requires positive depth in this domain and decrements it once. Each
reply reports the post-transition count. The C simple command path
checks both nested acquisitions and both releases.

The [timeout cases](mongo80/backup_barriers.py) retain both spellings
from the [8.0 reference](https://www.mongodb.com/docs/v8.0/reference/command/fsync/).
The field table uses `fsyncLockAcquisitionTimeoutMillis`. The syntax
block uses `fsyncLockAcquisitionTimeout`. Test both with 32-bit and
64-bit integers, plus a separate nonnumeric string requiring rejection
under each published integer constraint. Each invalid request is the
last operation on its private process. The C path must preserve the
submitted field, width and command outcome in a simple call. Acceptance
on an idle process does not establish that the timeout took effect.

In separate raw and C cases, change only one typed field to generic
binary after a successful control. Check the full zero, one, zero
lock sequence for `lock` and the field-table timeout. For
[`currentOp`](https://www.mongodb.com/docs/v8.0/reference/command/currentOp/)
require a nonempty unfiltered inventory with `$all` and no matches on
an unused namespace with `$ownOps`. Require a command error with a
positive code and message on each malformed request. A failed type
check is terminal so a possible lock cannot affect a later probe.

Only the field table specifies the unit and failure condition. The
[release contention test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/fsync_with_prepared_transaction.js#L75-L105)
identifies a conflicting prepared transaction. On the primary of the
single config shard prepare an insert. The 250 ms acquisition limit
must produce a command failure while the transaction remains prepared.
Do not send a separate command deadline. Give the reply ten seconds to
arrive. A missed observation is a failure. Abort the fixture on its own
socket and release any late lock during teardown. This cleanup earns
no credit. There is no exact latency requirement. Repeat with the
shorter syntax spelling on its own deployment, separately testing
the interpretation that it has the same unit and effect.

For each spelling, on two fresh deployments dispatch a lock with the default timeout on
a separate connection. Use the [published worker filter](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/fsync_with_prepared_transaction.js#L30-L45)
to prove the conflict. Require the original prepare timestamp on
repetition. Commit at that timestamp or abort. Use local acknowledgment
for both decisions. As in the release test, majority acknowledgment
can itself wait for the backup lock. The queued request must now take
exactly one lock. Unlock, read,
then repeat the short acquisition in the absence of contention. Require
one lock, release it and verify the decision-dependent contents again.

For [two owners](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/fsync_lock_unlock.js#L56-L126)
stop the balancer, finish migration and check membership before locking
through the router. An unlock without a lock fails. Check both primaries
directly with `currentOp` before, during and after a backup. Select an
idle namespace and check the top-level flag separately from the empty
list of operations. Target a
timed insert to each owner. Both must expire. Verify unchanged contents
and insert the same keys after release. A subsequent flush with
`lock: false` must not block a new write. Inspect the final rows on
each member. In a separate cluster apply the raw per-shard response
convention to two acquisitions and two releases. Require a count from
each named member at every depth, including zero. The manual requires
per-shard counts on acquisition but leaves their wrapper unspecified.
The public [SERVER-90566 example](https://jira.mongodb.org/browse/SERVER-90566)
shows the first and second acquisitions on a router in 8.0.0-rc4.
Use its `all.raw` path as a specific release prediction. Require the
ordinary `raw` map directly on release. This layout choice is separate
from the command's write barrier.
A fully decoded reply failing this prediction does not supply values
to later commands. Continue with independent member observations and
the rest of the fixed schedule. Count each failed prediction.

Reads see the unchanged data while depth is positive. A single insert
with a time limit and no possible release during its execution expires
at the command or item level, with code 50. A second timed insert
after one release still expires. An ordinary write after the final
release must succeed. Read back the exact collection contents.
The checks do not infer correctness from elapsed time.

The legacy [`currentOp` command](https://www.mongodb.com/docs/v8.0/reference/command/currentOp/)
requires admin. Check the lock flag and unlock information at every
depth. A predicate for a namespace with no operations selects no rows.
Under `$all: true`, the release
[index build helper](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/noPassthrough/libs/index_build.js#L130-L138)
selects a specific operation. The
[tenant command test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/serverless/native_tenant_data_isolation_curr_op.js#L28-L38)
selects inserts. Require an empty result for the idle namespace and
for inserts on this idle server. Require a nonempty result of commands
only for the matching operation type. Bracket these requests with
unfiltered, nonempty controls. Independently check the manual claim
that the flag overrides output filters.
The access policy for operation ownership still applies. No coverage
of backup snapshots, lock persistence, write fairness or concurrent
shard membership changes during a backup follows.

## Interrupting a blocked insert

The [interruption schedule](mongo80/interrupt.py) orders steps by
completion. A step with `start_before = n` starts on its own socket
before the preceding n steps. The only permitted overlap begins
after a successful lock and uses a ground request. Receive its
reply exactly once on the same socket with the initiating request ID.

1. Observe an insert through `currentOp`. Only a successful empty
   inventory under the held lock may be retried. Require one active
   row matching the namespace, operation and unique comment. Bind its
   integer ID only after the entire row passed.
2. Reject [`killOp`](https://www.mongodb.com/docs/v8.0/reference/command/killOp/)
   outside admin. A collection-independent
   [`$currentOp`](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/currentOp/)
   pipeline must still select the same operation and ID.
3. Request termination on admin. Its acknowledgment establishes that
   cancellation was requested. Wait separately for the insert to return
   Interrupted, code 11601. Recheck the pipeline for an empty batch.
4. Release the lock and read the original state. A new insert succeeds
   and the canceled document is still absent.

The offline compiler rejects an altered overlap or a literal operation
ID. A polling timeout fails the test. The contract makes no claim
about when an arbitrary operation reaches an interrupt point.

## Domain and obligations still open

The wire ceiling is fixed to 25. Default size advertisements have
exact checks on the three single-endpoint profiles. The model includes specific large change
events and uses a finite expression language. Numeric domains and
overflow policies vary by operator. It does not yet specify all capacity boundaries, general
locale comparison, numeric promotion, all malformed requests, arbitrary
nested array paths, general concurrent visibility, topology changes or
every error priority. Rules
for one option do not imply coverage of another. Every command with a
witness remains **partial**. See `coverage --details` for the current
inventory. Use profile and option review before extending a domain guard.
