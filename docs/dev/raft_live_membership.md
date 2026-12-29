# Live Raft membership

`raft-host` supports learner addition, promotion and removal. The current Mako
runtime exposes these operations through durable manager requests. The retired
standalone RocksDB/Raft service and C++ shell remain deleted. See the
[Mako book](../mako-book.md#live-replica-membership) for process configuration and
administration, and the [integration plan](../plans/live-replica-membership.md).

## Host API and ordering

`Host::change_membership(term, MembershipChange)` returns a proposal. The
`AddLearner(Peer)`, `Promote(id)` and `Remove(id)` operations change one member.
`change_membership_at(term, configuration_index, change)` also checks the current
configuration index inside the serialized Raft loop. Admission means local
persistence; wait for `ProposalStatus::Applied` to establish successful completion.
A timeout or Unknown does not cancel a proposal. Inspect membership before retry.

`status().membership` reports voters, learners, removed IDs and the committed
configuration index. The majority contains voters only. One
configuration entry may be uncommitted, and a new leader must commit its
current-term no-op before admitting a change. The old configuration commits the
change; it activates before the next protocol event. These rules follow the
single-member approach in [etcd Raft's implementation notes](https://github.com/etcd-io/raft/blob/main/README.md).

The leader exposes `status().learners` and `status().promotion`. A learner needs
an accepted current-term reply through its addition less than one configured
election timeout ago. Its missing suffix, through the last uncommitted entry,
must fit both inclusive `Config::promotion` limits. Defaults are 5,000 entries
and 2 MiB of command payloads. Either zero requires an exact match.
A learner that needs a snapshot, or is receiving or installing one, is never
ready. The leader counts entries as compacted from the moment it starts the
checkpoint that will drop them, and refuses to start a checkpoint while a
membership change is uncommitted. An installing learner saves new entries but
answers with an error, so a newly elected leader cannot count it as caught up.
`Host::set_promotion_limits` updates the pair locally in the serialized loop.
Each leader uses its own limits. A refusal includes the gap, freshness and
snapshot state. `change_membership_at_until` waits for known admission
refusals on promotion and preserves the requested term and index. Use the
remaining time on the same deadline to wait for application.

On a managed replica, status reads use a separate bounded worker and the
same fresh Raft read barrier. A manager awaiting a status reply can therefore
finish the read while a membership change is calling back into that manager
to check the durable receipt. All membership changes and lifecycle requests
stay on the serialized worker.

During a leadership term with learners, a deque of cumulative payload sizes
indexes the retained log. The host initializes it once, extends it on append,
trims it on compaction and discards it on stepdown or removal of the last
learner. Acknowledgements retain the byte total captured at send time.
Subtracting two totals gives the gap without rescanning the log. A 128-bit
total accommodates up to `u64::MAX` entries of at most `u64::MAX` bytes each.
Missing bytes from before the initial checkpoint are unknown, so a learner
below that checkpoint reports a lower bound and needs a snapshot.

Every transition clears previous heartbeat/read evidence and transport
correlations. Old worker replies carry the old configuration index and cannot
advance new quorum evidence. Removing a leader makes it step down. Removed IDs
cannot be reused, and the last voter cannot be removed. There is no force-remove
operation without the old quorum. Both voters are needed to shrink a two-voter
group; prefer removing a follower. Losing a departing leader before the survivor
learns the committed removal can leave that survivor waiting for the old quorum.

## Catch-up and persistence

Start a new replica with a fresh permanent ID and directory. Supply the original
bootstrap voter seeds, excluding the new ID. It cannot campaign before promotion.
An empty learner rejects the leader's tip probe. The leader reuses a checkpoint
or creates the first one, then sends the retained suffix. A completed snapshot
confirms only its own cut. A newer cut overtaking the learner triggers another
installation. Replies before replaying the learner's addition cannot authorize
promotion. Only the confirmed prefix enters voter progress upon promotion.
Learners receive entries and snapshots without contributing to quorum. Inbound
traffic carries the sender's committed configuration index. A replica may accept
a leader/candidate from a newer configuration even when its bootstrap list never
contained that ID. The header permits catch-up traffic; it never installs a
configuration. Known removed IDs remain rejected. This assumes trusted,
non-Byzantine peers, as does the rest of the transport.

`step_from_member` is the explicit core entry for newer-configuration append/vote
messages. Snapshot contact carries an explicit membership classification. The
fixed-membership checked entry and snapshot wrapper retain their original
contracts. Terms, sender identity and message shape still require validation.
An unadmitted process cannot vote; an admitted learner may vote for an eligible
candidate that already knows its promotion committed. Only the candidate's
committed voter configuration determines which replies count.

Bootstrap membership is part of the immutable authority in the same atomic
RocksDB batch that creates the common log. Reopening validates group, node,
durability and initial application identity while recovering original seeds.
Committed configuration records and checkpoint membership determine current
voters. Checkpoint membership is hashed with the manifest at the exact application
cut. Internal entries advance the application's prefix as `apply(None)`.
Offline engine conversion preserves both committed membership and uncommitted
suffixes. Missing membership in a Raft checkpoint is an error.

Peer wire versions are 5 for synchronous durability and 6 for asynchronous
experiments. Authority is `raft-host/3`. Old Mako log formats, membership files and
wire versions are not upgraded. The current development contract requires fresh
compatible logs; ordinary native RocksDB user-file adoption remains supported.
For a group adopted from preexisting user rows, joining replicas need the same
original seed data so their initial-state identity matches. Empty-created groups
can add empty replicas and catch up through snapshot installation and log replay.

## Verification scope

Core invariant verification covers the explicit admission methods. The
[dynamic-history theorem](../developer/upper-layer-contracts.md#dynamic-raft-histories-and-production-correspondence)
uses authenticated match evidence and serialized one-voter changes. It permits
promotion short of the tip. The verified host policy checks readiness separately.
The fixed-membership API contracts and tests remain intact.
Separate host tests cover growth, shrink, loss of quorum, failover, stale read
authority, removed nodes, CAS, late joins after all original voters leave,
checkpoint transfer, restart and offline conversion. Upper-layer Verus targets
check manager admission/completion decisions with negative controls. Runtime
process tests cover durable intents and historical OCC+2PC recovery through new
replica endpoints.
