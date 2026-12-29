# Live Raft membership

`raft-host` supports learner addition, promotion and removal. The current Mako
runtime exposes these operations through durable manager requests and the
[unmanaged embedded API](../mako-book.md#embedded-application-replicas). The retired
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
`change_membership_before` also bounds the wait for serialized admission. A
missing reply after enqueue returns Unknown. The embedded first add returns
Busy if its deadline wins before the direct writer releases the journal. After
that point the transfer must finish or fence the writer, even if the caller
has already received Incomplete.

`status().membership` reports voters, learners, removed IDs and the committed
configuration index. The majority contains voters only. Promotion requires the
learner to acknowledge the leader's whole log in the current term. One
configuration entry may be uncommitted, and a new leader must commit its
current-term no-op before admitting a change. The old configuration commits the
change; it activates before the next protocol event. These rules follow the
single-member approach in [etcd Raft's implementation notes](https://github.com/etcd-io/raft/blob/main/README.md).

Every transition clears previous heartbeat/read evidence and transport
correlations. Old worker replies carry the old configuration index and cannot
advance new quorum evidence. Removing a leader makes it step down. Removed IDs
cannot be reused, and the last voter cannot be removed. There is no force-remove
operation without the old quorum. Both voters are needed to shrink a two-voter
group; prefer removing a follower. Losing a departing leader before the survivor
learns the committed removal can leave that survivor waiting for the old quorum.

The notice to the departing server is best effort. An offline server can
reopen with its last local membership. A learner cannot campaign, even if
its old snapshot makes it look healthy. A former voter can still list itself
as a voter, but cannot win a quorum from the current group. An embedded open
rejects a locally recorded removal. Raw `Host::start` can reopen a known retired member as an
inert host. Use the current leader's committed configuration to determine
who belongs to the group. Never start a restored copy until the original
has stopped and cannot restart.

## Catch-up and persistence

Start a new replica with a fresh permanent ID and an empty directory. Supply
the committed group ID and voter seeds, excluding the learner from the voters.
Members learn both the Raft address and the transaction endpoint from the log.
The lifetime limit counts 256 active and retired IDs together. The first full
snapshot must name the recipient as a learner with the matching addresses and
the sender as a voter. Only after publication can it accept the suffix. It
cannot campaign before promotion. Inbound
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
An empty learner learns the group's original row identity from the first
authorized image, including when the founder adopted preexisting rows. The
durable image reference precedes publication into the working store. A restart
before the reference discards partial files. A restart afterward completes
publication against the same local database identity before suffix replay.

## Verification scope

Core invariant verification covers the explicit admission methods. The existing
Raft refinement proves fixed membership; it does not prove the dynamic host
protocol. Its original fixed-membership API contracts and tests remain intact.
Separate host tests cover growth, shrink, loss of quorum, failover, stale read
authority, removed nodes, CAS, late joins after all original voters leave,
checkpoint transfer, restart and offline conversion. Upper-layer Verus targets
check manager admission/completion decisions with negative controls. Runtime
process tests cover durable intents and historical OCC+2PC recovery through new
replica endpoints.
