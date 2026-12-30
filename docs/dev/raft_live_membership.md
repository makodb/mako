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
configuration index. The majority contains voters only. One
configuration entry may be uncommitted, and a new leader must commit its
current-term no-op before admitting a change. The old configuration commits the
change; it activates before the next protocol event. These rules follow the
single-member approach in [etcd Raft's implementation notes](https://github.com/etcd-io/raft/blob/main/README.md).

The leader exposes `status().learners` and `status().promotion`. A learner needs
an accepted current-term reply through its addition. Less than one configured
election timeout may have elapsed since the start of that RPC. Its missing
suffix, through the last uncommitted entry, must fit both inclusive
`Config::promotion` limits. Defaults are 5,000 entries
and 2 MiB of command payloads. Either zero requires an exact match.
A learner that needs a snapshot, or is receiving or installing one, is never
ready. The leader counts entries as compacted from the moment it starts the
checkpoint that will drop them. A pending promotion returns `HostError::Busy`
for a checkpoint that would discard entries through a cut the learner still
needs. Confirming the cut or committing the promotion unpins it. An installing
learner saves new entries but answers with an error, so a newly elected
leader cannot count it as caught up.
`LocalHost::set_promotion_limits` updates both limits on a direct founder.
The first add transfers this pair when it retires the direct writer.
`Host::set_promotion_limits` updates the pair locally in the serialized loop.
Each leader uses its own limits. A refusal includes the gap, freshness and
snapshot state. `change_membership_at_until` waits for known admission
refusals on promotion and preserves the requested term and index. Use the
remaining time on the same deadline to wait for application. A successor can
commit a promotion it inherited even if the learner is offline or now needs
a snapshot. Readiness applies at proposal time.

The old quorum commits the promotion. The proposal remains `Committed` after
local application until a majority of the new voters acknowledges that
committed membership. The leader counts itself and successful current-term
appends that report the installed configuration and cover both the change
and the highest entry already sent before the switch.
`status().membership_confirmed` exposes this count, and
`status().membership_confirmation_index` gives the required index. The
leader gathers fresh evidence after a leadership or configuration change.

During 2 to 3, an old voter can store a promotion and a later write together
while missing the commit notice. It still campaigns with the old voter set.
If the new voter knows about the promotion but lacks the write, the old voter
will reject its vote request. Freezing the confirmation target at the switch
covers this case without requiring the learner to match a moving tip.

Ordinary `Host::status()` and `Message::ReplicaStatus` read a published value
without waiting for I/O or quorum. Embedded status reads a single host
publication so snapshot progress and health agree even as installation
finishes. It checks the log and shard failure flags separately, without
taking the application lock. The reader computes `contact_age_ms` from
a private monotonic timestamp, so a blocked writer cannot freeze a healthy
report. A follower or learner records contact on authoritative AppendEntries
or validated snapshot traffic, timed from receipt. Changing terms, voting or
resetting an election timer cannot renew it. A leader uses a won election or
a newly confirmed current-term voting round, timed from the start of the
request. An old match index, a learner reply or the promotion confirmation
count cannot renew it. A sole voting leader already has a majority.

After three configured election timeouts without contact, `contact_expired`
sets `healthy()` false and `stalled` identifies the missing leader or majority.
The initial grace period starts at group startup. There is no age before
first contact. Installation, storage failure and known removal independently
prevent a healthy report. Contact expiry does not change the Raft role or
establish a lease. The runtime's process health poll still reports storage
failures separately. A temporary partition must allow the process to stay
up, receive new heartbeats and recover.

The first add excludes `check_authority` and `ConfirmLeader` while the
direct writer hands the journal to Raft. The worker keeps that exclusion
until it settles ownership, even if the caller times out. Both a handoff
and a history advance can pause new coordinators. A history advance leaves
the driver in place and can still allow a fresh leadership check.

On a managed replica, authoritative membership queries use a separate
bounded worker and a fresh Raft read barrier. An observation advertising a configuration
newer than the barrier is retried. A manager awaiting a status reply can therefore
finish the read while a membership change is calling back into that manager
to check the durable receipt. All membership changes and lifecycle requests
stay on the serialized worker. A waiting promotion has no authority to
propose. Dispatch and withdrawal compete for the same manager registry
version. Only the winner of the dispatch write may send the first attempt,
to one endpoint. A definite refusal allows withdrawal again. An unknown
result or recovery while dispatching closes withdrawal permanently. Subsequent
attempts still require the exact durable receipt and configuration index.
The registry reserves space for the withdrawal receipt until withdrawal
is permanently closed or the request is withdrawn.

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
group. Prefer removing a follower.

A survivor can save a leader's removal and start a new term before receiving
the last commit notification. The old heartbeat can no longer establish
leadership. When the survivor asks for a vote under the old configuration,
a reachable retired host can report its durable commit, even at a checkpoint
boundary. It grants no vote. The candidate must already have the pending
removal and match the reported position, term and cumulative fingerprint.
It saves the commit before installing the configuration, cancels the old
campaign and runs a fresh election. If the departing leader is gone before
the survivor learns the decision, the survivor can still be left waiting
for the old quorum.

The notice to the departing server is best effort. An offline server can
reopen with its last local membership. A learner cannot campaign, even if
its old snapshot looks healthy during the initial grace period. A former voter can still list itself
as a voter, but cannot win a quorum from the current group. An embedded open
rejects a locally recorded removal. Raw `Host::start` can reopen a known retired member as an
inert host. Use the current leader's committed configuration to determine
who belongs to the group. Never start a restored copy until the original
has stopped and cannot restart.

## Catch-up and persistence

Start a new replica with a fresh permanent ID and an empty directory. Supply
the committed group ID and voter seeds, excluding the learner from the voters.
Members learn both the Raft address and the transaction endpoint from the log.
The lifetime limit counts 256 active and retired IDs together. The host
checks uniqueness of each current Raft and transaction address after
normalization. A removed server's ID stays retired. Once the owner is stopped
its addresses may be used for another ID.

`crates/replica_address.rs` is the common parser in the host and transaction
protocol. A bind may use the wildcard or port zero. An advertised address
requires numeric IPv4, a nonzero decimal port and at most 512 input bytes.
Multicast is refused. Ports are stored in decimal without padding.
Bootstrap and membership requests are normalized before admission.
Membership validation rejects any address whose spelling would change
during normalization, including in a committed entry or checkpoint.
`Config::listen` is the Raft bind. An initial voter advertises its `Peer`
pair. A learner with a mapped bind supplies `Config::address` explicitly.
Both the journal and the first image check the advertised addresses.

An empty learner rejects the leader's tip probe. Its first full snapshot must name
the recipient as a learner with the matching addresses and the sender as a
voter. The leader creates a checkpoint if its existing cut predates the
required membership. Only after publication can the learner accept the
retained suffix. A completed snapshot confirms only its own cut. A newer
cut overtaking the learner triggers another installation. Only the confirmed
prefix enters voter progress upon promotion. Learners cannot campaign or
contribute to quorum. Inbound
traffic carries the sender's committed configuration index. A replica may accept
a leader/candidate from a newer configuration even when its bootstrap list never
contained that ID. The header permits catch-up traffic; it never installs a
configuration. Known removed IDs remain rejected. This assumes trusted,
non-Byzantine peers, as does the rest of the transport.

A peer may have compacted farther than the leader's last known match.
On rejection the leader checks the reported boundary against its own retained
index and term, then tries an ordinary append with that previous entry. The
hint only changes the next probe. Only a successful check earns match credit.
Snapshot transfers are ordered by leader term, membership index and a
per-worker counter. Begin, Chunk and Finish must identify the same transfer,
sender and cut. Superseded messages are refused before touching staging.

One fixed 64 MiB data allowance covers voters, learners and snapshot workers
per group. It includes room for a command up to the fixed protocol limit.
Retiring workers retain their permits until the send finishes. Votes and
empty heartbeat probes can proceed without a permit. Two missed multi-entry
replies halve that peer's attempted count, down to one. A successful data
append doubles the cap up to 4,096 entries. Ordinary batches still carry at
most 4 MiB, with a single larger command sent alone. Local command limits
apply at proposal admission.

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

All peers use wire version 9. The receiver checks the separate
`sync_writes` flag, group and destination before dispatching a request.
Authority is `raft-host/4`. Old Mako log formats, membership files and wire
versions are not upgraded. Use compatible logs. Only timestamped RocksDB
seeds with the Mako row comparator can be adopted.
An empty learner learns the group's original row identity from the first
authorized image, including when the founder adopted preexisting rows. The
durable image reference precedes publication into the working store. A restart
before the reference discards partial files. A restart afterward completes
publication against the same local database identity before suffix replay.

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
