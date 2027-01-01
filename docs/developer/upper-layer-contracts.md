# Upper-layer contracts

The upper protocol composes distributed OCC + 2PC, sharding and migration over
explicit storage, transport and journal contracts. The
[OCC + 2PC plan](../plans/occ-2pc.md) records its current qualification. Earlier
upper-gate timing and dependency qualification is in the
[upper-layer plan](../plans/upper-layer-verification.md).

## Verified decisions and tested composition

`sto_core::protocol::verified::two_phase` verifies executable coordinator and participant
state transitions. The coordinator counts named participants, requires every
write-lock acknowledgement before any Yes vote, requires every Yes before
Commit, and requires confirmation of a saved decision before recording it.
A terminal decision cannot change. Completion requires an acknowledgement from
every member. Preparing and Prepared retain protection and cannot abort locally.
The specifications also require successful progress when their preconditions
hold, so a reject-all implementation does not satisfy them.

`sto_core::protocol::commit` calls the complete executable coordinator loop in
`verified::driver`. Its callback contracts record one invocation's named locks,
votes, decision and completion replies. The verified loop acquires every lock
before validation, proposes Commit exactly when every member votes Yes, never
cleans up after a Prepare attempt, and visits every completion target even after
an error. Acknowledgement requires all completion replies. The ordinary Rust
adapter owns immutable descriptors and error conversion; serialization, payload
equality and physical callbacks remain contract obligations checked by component
tests. The proof does not claim those concrete adapters are verified.

The journal calls the executable policy in `verified::journal`. It proves
terminal immutability, private Prepare and once-only publication from live rows.
A completed digest can acknowledge a retry but cannot supply a new effect.
`verified::commit_history` keeps the original payload as proof history and
proves participant agreement and exact effects for arbitrary finite histories.
Replay from a checkpoint with the same stored evidence preserves that evidence
and every new effect through a contiguous committed suffix. The proof assumes
deterministic hashing and requires no injectivity assumption for publication
safety. Coverage lemmas connect the driver's named Yes/completion sets
to durable prepared/finished journal state under Prepare-before-Yes and
Complete-before-reply contracts. The
[completed composition plan](../plans/protocol-composition-proofs.md) records
qualification of OCC histories, migration, membership and the other extensions.

For a database with one owner and no migration, `verified::sessions` extends
that journal policy through result removal. It projects an arbitrary session
and number onto a sequence of journal steps, gateway runs and replies, seals,
acknowledgements, closes and expirations. Once sealed, the number stays sealed
and can never publish again. A final result survives until the prefix covers it
or the session ends. Only a completed Abort of a gateway run is not final. The
proof also covers a terminal gateway reply with no storage transaction. That a
token is random and unique is an assumption. The adapters supply the correspondence between map entries,
the worker's active reservation, the logged clock sample and that projection.
The client must acknowledge only results it knows and numbers it will never
send. The database independently refuses to cross unfinished work.

The admission core verifies stream, lease, attempt, term, sequence and receipt
rules. The ordinary `Lane` wrapper refuses execution changes once the physical
participant is frozen. Transaction control messages have a separate stable ID;
a late terminal receipt must not release another attempt on the same stream.

Sharding/migration proofs establish routing, admission, drain, transfer,
reconciliation and publication properties under their own storage contracts.
Production and isolated drivers call the same actors.

## Migration range-lock contract

`mako-sharding::range_lock` defines the provider contract. The shared transaction
layer implements it in `sto_core::protocol::range_lock`, exposed through
`mako-storage-api` for either storage mode. Sharding publishes non-serving
admission before reserving the range. Acquisition blocks new overlapping
ordinary access; existing admitted transactions may finish. Guarded migration
I/O waits for their pins to drain, including retained prepares and uncertain
transactions. The initial implementation conservatively waits for all earlier
shard pins, even those unrelated to the selected range.

An I/O scope binds the exact logical range, canonical migration identity and
physical shard. Runtime migration mutations reject missing or mismatched
scopes. Final source scans, destination copy and cleanup hold scopes; live
source precopy is advisory. Physical row effects still use OCC + 2PC and the
selected journal. A guard's drop never unlocks the range. Explicit finish
requires terminal ownership publication and completed cleanup; the published
metadata continues to fence retired owners after release. Recovery resets the
guard incarnation with admission closed and old effects settled, then rebuilds
reservations using restored transaction pins.

The provider's epoch `BTreeMap` accounting now executes `verified::epochs`:
enter/release preserve exact pin counts, cuts cannot wrap or discard pins, and
drain is equivalent to the absence of live epochs at or before the cut. The range
adapter calls `verified::ranges` for overlap admission, current incarnations,
I/O entry/exit, finish and reset policy. `verified::range_history` proves migration
I/O excludes overlapping transaction holds, uncertain completion retains pins,
prepared pins cannot be released, guard drop retains reservations and stale
guards cannot affect the current reservation.

`transaction_range_bridge` imports these canonical definitions only for sharding
verification. Live-pin coverage plus the verified epoch query establishes the
same `drained` predicate consumed by the existing capture/final/retire proofs.
Guarded I/O implies no selected logical holds, including absent-key predicates.
The bridge also proves that arbitrary certified migration paths preserve logical
values and writer provenance; the existing placement invariant makes subsequent
admitted reads observe that image. Executable sharding still depends only on its
`RangeLocks` interface. The runtime must map every retained logical hold to its
live pin and preserve that mapping through recovery.

Those history results assume affine Pin ownership, mutex serialization, exact
range/identity comparisons and the controller's publication/cleanup obligations.
The ordinary Rust map/scoping adapter and physical reconstruction still need
boundary, lifecycle and race tests; they are not a whole-function Verus proof.
No new trusted axiom was added. Separate storage and recovery integration tests
check the actual callback scopes for both engines.

## OCC storage contract

`verified::occ` proves serializability of arbitrary finite committed histories
under this contract. It constructs a permutation of transactions ordered by each
global write-lock barrier's position in the execution trace. HLC values are not
used as serialization points. Every external observation sees the last preceding
writer in that order; conflicting writes follow the same order. A predicate
covers every logical key in its range, including absent keys, and tombstones
retain writer identity. A positive witness includes an unbounded predicate and
a committed writer with an uninstalled row, so the theorem does not require all
physical installation to have finished.

The premises are local storage/effect obligations: frozen observations and
intents; each write lock acquired before the global barrier and retained through
installation; exclusive conflicting locks; reads returning the latest installed
committed version; and post-barrier validation detecting both intervening
versions and other retained locks. The executable coordinator establishes the
global lock-before-validation ordering through its callbacks. Journal composition
excludes aborted and private prepared effects. Migration's exclusion and logical
stutter preserve the key/value and writer interpretation across owners. Exact
byte payloads, read-your-writes overlays, physical lock restoration and engine
validation remain adapter contracts. This proves committed-history serializability,
not opacity of aborted attempts or strong historical snapshots.

Each participant collects a fixed read/write set before its lock acknowledgement.
It exposes committed data and private read-your-writes. Present reads, absent
reads, tombstones and scan predicates all contribute to validation. A failed
application operation cannot be ignored to publish a partial transaction.

Lock succeeds only after acquiring conflict protection for every frozen write.
No committed value is installed by Lock or Prepare. Locks remain held until the
saved terminal outcome has physically completed. Final validation checks every
observation against current versions and conflicting write protection, including
inserts/deletes that could invalidate absence or range predicates. Every live
writer, including gateway operations, must participate in this protection.

The coordinator starts final validation only after every member acknowledged
its write locks. This supplies a candidate serial position between execution
and validation under the storage contract. It does not require a shard-wide
reservation. The small history explorer checks two- and three-shard point,
absence and predicate cycles against an independent serial-order oracle. That
finite exploration is not a proof of the physical storage implementation.

Native preparation exports immutable owned redo after validation. Recovery must
reconstruct equivalent write protection from that saved intent before admitting
new conflicting work. Recovered redo must equal the saved intent. A restoration
failure fences service; it cannot revoke a Yes vote. An installation failure
after saved Commit also fences service and requires recovery. Unexpected
prepared-worker teardown fences admission before releasing native locks and
retains its migration pin until shard retirement.

The Masstree and direct RocksDB STO adapters supply these physical facts. The
transaction manager tests use synthetic datatypes; each engine runs the shared
storage conformance scenarios and its own component suite. The outer protocol
gate links neither native implementation.

## Journal and authority contract

`journal::Journal` provides atomic transitions, authoritative lookup and an
explicit durability policy. Apply errors may follow persistence. An
acknowledgement confirms the requested operation against the saved state under
that policy. Lookup must observe the current authority's prefix.

- Begin binds the immutable coordinator descriptor.
- Prepare saves final row intents and any gateway receipt before Yes. It does
  not publish committed rows.
- Decide saves one immutable Commit or Abort at the coordinator. A trusted
  coordinator submits Commit only after all Yes votes. Its compare-and-set must
  serialize against recovery's attempt to choose Abort for a pending record.
- Complete records the participant outcome and committed row effects together.
  In that same change a prepared participant replaces its row vector with a
  SHA-256 digest. An Abort before Prepare has no digest. Duplicate completion
  cannot repeat or change effects.

The descriptor fixes membership, leases, timestamp, recovery endpoints and
policy. Descriptor and gateway receipt comparisons remain exact. Prepare
retries compare live rows byte for byte. After Commit they compare the digest
of the ordered rows, including table, length-delimited key, value presence,
length-delimited value and complete timestamp with term. Detecting changed
rows at this point relies on SHA-256 collision resistance. After Abort every
Prepare fails. With multiple owners or migration enabled, a local Complete
supplies no durable evidence that every other participant finished. These
journals retain terminal records for recovery and late lookups.

A single-owner journal issues session IDs in host log order. Each database
persists the highest ID it has issued, including after its last session
expires. Group members use the common host position for ID allocation and their
own application position for session revisions. A position can be issued twice
if the log tail is lost, as without synchronous writes or persistence. The
opening leader therefore adds a random 128-bit token, which the Open record
saves with the session. Every replica refuses an all-zero token both at
Open and when restoring a saved session. The coordinator stores the session ID in
`TransactionId.incarnation`, the token in `token` and the number in `attempt`.
Every request, packet and lookup that names the session must carry the token. A
wrong or missing one gets SessionExpired before it can reach a result. An
attempt claims a worker lease with that ID and a run counter. A different
number must acquire a fresh lease after cleanup, so even if numbers arrive out
of order the packets within a lease are still monotone. Changing workers cannot
create another copy of a number. The numbered gateway sends a prefix alongside
the immutable request. The sequential SDK sends the preceding sequence.
Pipelined requests can use smaller prefixes. A bare gateway request has no
token and cannot use a session. On reconnect the SDK reads the saved grouping
token for that request. An already closed group can still replay its closing
reply until it is acknowledged. The embedded allocator tracks completed holes
across workers and piggybacks its contiguous prefix on registration. Rollbacks
before Begin can move that prefix without reaching the log. Before handing
out a recoverable ID more than 65,536 ahead of the logged prefix, the
allocator holds its reservation while a Touch saves the prefix. A runtime
client without an external result handoff can defer this check until its first mutation.
Even a lost Begin can then be sealed after a restart. A delayed smaller
prefix has no effect.
Only the API receiving a terminal reply may close
a delivery gap. While a prefix is in flight no earlier number it covers can
acquire a new reservation.

A gateway GET reserves a number with the same token, window, result budget
and checks against live bodies and participants. A completed read advances
the leader's in-memory prefix and activity time. Outstanding read numbers
fence reuse as a mutation and remain retryable after a limit reduction.
The next request admitted for logging includes the maximum
acknowledged prefix even when its own packet carried an older one. Only log
application deletes durable results. Term changes clear the local progress,
so clients keep sending their contiguous prefix across failover. The new
leader may still have a previous write receipt and the last logged idle time.
It cannot re-execute a committed write. A caller must repeat the same intent.
The runtime client keeps the kind of its last attempt so that even after
failover a request to resolve a read can check the session without sealing
the missing registration as an aborted write. A bare transaction ID alone
cannot distinguish a quiet read from a write whose Begin never arrived.

The embedded point API keeps the identity private. A live session supplies
the same numbered reservation, including the token, window, budget,
participant pins and leader-local prefix. Each attempt can retire its own
number without a handoff because it cannot register a transaction. The
allocator still waits for every lower number, including any lost explicit
commit reply. Before Open or after the idle limit, admission checks the
session limit under the session book lock and uses a fresh unnumbered
stream lease. These reads count towards the handle's window. They cannot
issue a session ID, remove an expired session or reach the write path.
Expiry and creation of the next session remain logged operations.

The worker holds its own number from locking or restoring rows until it
installs and releases them or completes an abort. This hold survives loss of
the Complete reply. The leader blocks a prefix covering the oldest such
number, close and idle expiry. A retry of the same number can still reach
the original worker. It finishes local publication before handing back the
saved result, even when Complete is already in the log. These holds are
local admission state. If a replacement leader retires a result needed by
a worker still holding rows, the old replica fences before applying that
removal. Restart releases the worker and replays the same durable records.

The leader excludes running reservations before proposing idle expiry.
Application checks the logged time, saved session revision, current timeout
and absence of unfinished records. A saved gateway reply refreshes activity through a
logged Touch. A lookup or resolution does not. Only recoverable operations
use result resolution. A known read has no decision to look up. On a reusable
stream the client returns `RouteChanged` so the caller can repeat the read.
After unconfirmed cleanup the lookup still returns `Transport` and the
stream stays fenced. A resolution which finds
no registration for a recoverable issued number proposes a Seal. The log order decides
between it and a delayed Begin. The winning Seal occupies the number like a
control reply, so the result is a final Abort and the prefix can pass it. A
leader refuses to seal a number whose body it is still running. A number that
was never issued stays Unknown. Close removes a session like expiry, but at
the request of the client, and both refuse a running or unresolved transaction.
An Abort saved after its caller gave up can lack its Complete. The leader
writes it when it finds the session idle.

The gateway may run a mutation again under its number, but only over a completed
Abort of the same session. The new Begin replaces that registration. A Commit,
a control reply or a seal closes the number. The reservation held by the
dispatcher covers all runs. The final answer of a mutation which never committed
is saved as a control reply, in place of its last aborted run. Each run claims
a fresh lease, so late packets of an earlier one are refused.

`result_bytes` bounds the encoded results per session. The leader compares it
when it reserves a new number, after subtracting the effective prefix. At
capacity only a retry or the first number after that prefix may start.
Compatible reservations cannot both use this exception at the same logged
prefix, and the window still applies. Replay skips the byte check. No replay
step reads the local clock. The batch that changes the prefix or expires the
session also removes the corresponding transaction and gateway receipt keys.
Replies without a storage registration occupy separate keys in the same window.
The persisted transaction clock floor remains after their removal.

`CommitLog` requires `Journal`, so `MemoryLog`, `LocalLog` and `ReplicatedLog`
all supply the same journal contract directly. No missing implementation can
silently select an in-memory journal. `MemoryLog` is for tests, with an explicit
volatile opt-in for native fixtures. `LocalLog` and `ReplicatedLog` are typed
specializations of `mako_runtime::log::Log<C>` and share one command codec and
state machine with either `LocalHost` or Raft authority/read barriers. Both ordering drivers persist the
same RocksDB log format through `raft_store::journal`; a local append saves its
commit prefix atomically, while Raft controls that prefix through consensus.
Both adapters use a common RocksDB data image. Direct application installs every
committed effect immediately. Masstree keeps a full RAM image and batches the
same committed effects into RocksDB. The log covers any materialization gap.
Prepare remains private intent. A participant in either engine holds its write
locks, checks the versions it observed and requires a strictly later HLC for
each key, including any deleted key. It binds the transaction ID and exact
redo to those locks before returning a vote. The redo is in table and key order
in both engines, so either can rebuild a vote that the other one saved. A new
LocalLog or Raft Prepare proposal must match that live reservation. It must also
avoid every row of a saved, unfinished transaction, because after a restart or
election those locks may not be held again yet. A repeated Prepare must match
the saved journal entry. Recovery rebuilds undecided reservations before
admitting new work. A decided commit never seeks another vote.

One native WriteBatch publishes timestamped rows, protocol metadata, receipts,
replay identities and the final log position. A new effect must extend each
key's head, including earlier writes in the same batch. An exact replay of a
saved position does no work. A changed payload at an installed timestamp is
corruption. A new, older effect in a decided prefix indicates a protocol
failure and fences the store.

Checkpoint creation flushes through the exact application cut before taking the
native RocksDB snapshot. Saved Complete effects are included even if affine
installation is still pending. The host publishes durable snapshot authority
before trimming. Startup validates the data/metadata cut, rebuilds Masstree when
enabled, and replays the missing committed suffix. Both adapters read the same
checkpoint and can be selected on restart without conversion.

The recovery core verifies contiguous materialization beginning at D + 1,
materialization ending no later than A, checkpoint equality D = A, and rejection
of a durable position beyond log commitment C. It also verifies prepare-count
coverage, publication before trimming and replay from restored durable progress.
For an embedded writer the live materialization position includes memtables.
Checkpoint creation forces the journal and flushes the families through that
position. On restart D comes from the surviving receipt, which can be earlier
than the last live position.
The runtime and storage adapters establish the inputs to these policies. Verus
does not prove native WriteBatch atomicity, serialization, checksums, filesystem
persistence, timer scheduling or reconstruction of physical locks. Separate
component and crash tests check those obligations. The source audit follows the
current protocol-index validation and native RocksDB checkpoint publication
paths. The retired file-only checkpoint writer is no longer an adapter target. The upper gate has semantic
negative controls for skipped records, unapplied effects, lagging checkpoints
and recovery beyond commitment.

Synchronous storage is required to advertise durability. MemoryLog has no
restart guarantee and requires explicit development/test configuration. A
transaction cannot mix durability policies.

The participant service restores unresolved prepares before new foreground
admission after startup or authority change. Only the coordinator may resolve
Pending to Abort. A participant timeout or unreachable coordinator retains
prepared protection. Saved Commit requires eventual completion, never rollback.
The native replica adapter may fail closed if another leader's prefix arrives
while old native transactions remain active; restart reconstructs that replica.

Gateway receipts bind the exact request and response to prepared intent and
completion, including no-change mutations. A pending prepared
gateway operation must not execute again under a fresh transaction ID.
Only legacy requests may use the bare receipt lookup or journal scan. For a
numbered request the log checks the full session key and sequence under the
same lock as the saved response. A replicated read requires a current leader
barrier and a term check, including when a reservation returns a group reply.

The read-only driver shares the write lock barrier, timestamp selection and
membership checks. `ValidateRead` requires the same locked attempt and a
current, unmodified participant. The engine checks the observed versions,
absence and predicates and binds the common time with an empty row set.
While protection is held, a fresh read barrier must confirm the original
authority. These checks certify the observations without a vote, publication
or decision. The driver sends unprepared cleanup to every member even on
failure. A standalone scan or embedded point read can resend a lost cleanup
request once to the same participant with the same lease and sequence within
its deadline. Even after demotion, the embedded worker may release its own
unprepared read. Only a local `Abort` with the same owner can do this. Its
origin is private to the local dispatch queue. Network requests, claims and
data operations still require leadership. Health and payload admission,
lease, sequence and phase checks still apply to the release.
The caller can time out while the worker still owns the stream. Only the
terminal Abort can finish waiting for its bounded RPC after the deadline.
Unconfirmed cleanup still fences the affected stream. A runtime client
whose release was not confirmed gets `Transport` and needs a new stream.
When the stream is reusable, interrupted reads and failed quorum discovery
return `RouteChanged`. The existing whole-transaction retry loops accept
that code, `Busy` and `Conflict`. A standalone gateway GET or scan can
rediscover the leader within its original deadline. A mutation with an
uncertain outcome retains its original identity and must be resolved.
Embedded DB gets and `multi_get` keep the entire result private until certification and cleanup
finish. Only this repeatable body can restart with a fresh authority and
lease under the same deadline. A completed write has been installed by all
participants. Current version validation, a majority barrier in the same
term, and recovery before admission on a new leader preserve that ordering
across threads and terms. Explicit embedded transactions still use
`with_handoff` and the logged driver even when they only read.

Raft consensus, RocksDB atomicity and their recovery are component obligations.
The upper tests supply journals that can acknowledge, refuse, persist before a
lost reply, or crash and restore owned bytes. They do not simulate consensus.

### Interrupted creation of a bound journal

`raft-host/src/bootstrap_core.rs::decide` is the executable admission policy.
The caller supplies evidence under the data and journal leases, after checking
the format, schema, placement, origin and founding server. The caller also
checks the applied term and fingerprints before handing those leases to writers.
Only a successful plan provides a live journal binding. Offline inspection
retains the checked entries and lease separately. An absent selector means
the generation is private. A selected generation must have its original
data ID. Only explicit creation can start without a marker. An unassigned
marker from a lower-level engine open also needs explicit permission.

| Durable observation | Next action |
| --- | --- |
| No selected data, journal or receipt | Start the marker or continue the marked import |
| Marked data at zero, no journal | Create a private journal bound to the data ID |
| Matching, pristine journal and marker | Append the founding no-op for a direct singleton, or finish the empty journal for a Raft voter or learner |
| Matching direct journal with only the founding no-op and marker | Apply once if still at zero, then finish |
| The creation record is sealed and the data ID, group, server, settings and native journal identity match | Use ordinary recovery, including the membership and history checks |
| Foreign or missing authority, impossible position, or any other marked journal | Refuse before opening either existing store for writing |

The pristine journal has zero sequence, term, commit and entries, no vote and
no snapshot. The founding record is sequence one, term one, a vote for this
server, commit one and exactly one term-one entry containing the single byte
zero. Count the uncommitted suffix too. A direct singleton cannot reopen an
unmarked pristine journal. A joining learner can finish creation at zero and
still wait for its first snapshot.

History defaults are independent of the creation record. A settings-only
command at cutoff zero still occupies an ordered position. Neither that
command nor a positive cutoff is a valid step in the founding journal.
The direct RocksDB node applies local defaults after recovery and starts
the collector after listener startup. Replayed settings take precedence.

The storage adapters implement these publications in order.

1. Lock the controller before deciding whether data exists. Validate a
   stopped native source before moving it. Write, sync and rename
   `ADOPTING.next` to `ADOPTING`, then sync the controller. This checksummed
   record binds the data ID, group and server, journal location, first voters,
   mode, logical and physical tables and working placement. Save the configured
   journal path and its resolved parent. Locations within the backup root are
   relative to it, so a stopped pair can still move together. Only the lone founding voter
   can supply different addresses. Move the source to `generation-0`, sync the new
   parent and then the old parent, or create the generation and sync its parent.
2. Keep the timestamped seed rows in place. Initialize the bytewise metadata
   family, catalog, counts and baseline. Both the intent and the format record
   include the row comparator name `mako.Hlc128BE.v1`. A single batch publishes
   the data ID, format, position zero, generation and applicable profile.
   A retry checks that batch before repeating any catalog work. A format
   without its ID or an ID without its format is corruption.
   Sync before selecting the generation
   through `CURRENT.next`, its file sync, rename and directory sync. Publish
   the relative public link and sync its parent. Bind the distributed schema.
   For a paged initial export, persist the complete source digest in
   `IMPORTING` before copying. Verify the repeated scan and the saved rows
   before atomically replacing it with `BASELINE`. Until then, refuse
   history changes, sealing, checkpoint transfer and service. An unpublished
   generation cannot contain a paged import or journal metadata. A learner
   checks the data generation as well as physical families. Each batch that
   changes rows advances the generation, which survives the removal of the
   last tombstone. The physical check covers native seeds at generation one.
   When the log adapter receives separate working tables, check them before
   creating the backing directory or binding either identity. Check persistent
   working data by the same rule. For Masstree, scan the same rows that an
   initial export would copy, including timestamped deletes.
3. Under the journal lease, a sole founder confirms the recorded random
   group ID in `.log.allocating` by file sync, rename and parent sync.
   This binds the startup setting, server, seed, durability and data ID.
   Initial quorums and learners use their assigned group ID.
   Claim `.log.creating` or a free numbered sibling exclusively. Check
   ownership and the native base identity before discarding private files.
   Remove those ownership files before publishing the journal. Its first batch
   includes the identical data ID, group ID, server, membership and empty
   hard state. Flush, publish the format, sync the staged directory, rename
   to `log` and sync the journal and its ancestors. A retry may replace the
   private stage while retaining the allocation. Check any surviving
   allocation against the selected header, unlink it and sync the parent
   before proceeding. The unbound manager log follows the same ordering.
4. A direct founder saves the vote, no-op and commit atomically before applying
   its receipt. Flush buffered application effects and add the digest of
   the journal's native `IDENTITY` to `ADOPTING`. Rename it to `CREATED` and
   sync the controller. Only after completion may a founder persist a
   changed address or a Raft driver begin ordinary operation. The initial
   roster remains binding until Raft commits a membership change.

For a move, check the application position against the old committed prefix
before appending the address change. Committing a retained suffix must never
make an application that was ahead of the journal look valid. For a managed
shard, read the manager's registry under the data and journal leases. A pending
replica change for this shard reserves the saved membership index. Refuse the
move with `Busy` so the same request can finish at the saved addresses.

For a shared journal, first rename a synced `GROUP.next` to `GROUP.creating`
and sync the root under the group lock. The intent pins the actual group ID,
catalog, every local data ID, startup setting, voters, server and placements.
Each member binds its role and a digest of its parent and the ordered member
IDs before selecting data. Check all member intents before opening a writer.
The journal binds the ordered map of IDs. The lowest logical ID gets the
control receipt. Replace the intent with a synced seal containing the
journal's native identity digest and every data ID, then clear member markers
one at a time. Rename the seal to `GROUP` and sync its parent. On retry a seal
requires the pinned journal even if no member markers remain.

MongoDB publishes `MAKO_REPLICA.creating` with both store IDs and the ordered
peer mapping before opening either native database. The private store must be
present once the document store starts. After the document table and seed
are ready, rename the enrollment to `MAKO_REPLICA` and sync its parent.

A simulated data import chooses a private namespace and checks all versions
on cold reopen before publishing `CURRENT`. A stop before selection can leave
unreferenced objects. During creation a retry may inspect a fenced generation
under its lease, using private metadata and WAL copies. Only after checking
the application and journal may it publish a verified copy in a new namespace.
The old fence stays in place. An unclean writer in a finished database still
requires explicit recovery. A new tiered journal syncs
and renames both `JOURNAL-S3` and `FORMAT` inside its private directory.

The proof in `raft-host/verification/bootstrap_proofs.rs` allows every atomic
publication to survive or be lost. Interrupted private work repeats the same
observation. The first surviving intent fixes the data and group IDs.
Saving the founder allocation and rebuilding the private stage preserve them.
The proof covers any finite sequence of stops and completion within six
successful steps, assuming I/O eventually resumes. A separate lemma covers
the intermediate cut after pinning the journal and before retiring the marker.
Bootstrap leaves established stores and refused observations unchanged through
any number of retries. Ordinary post-bootstrap writes are outside that claim.
The adapters assume exclusive leases, a stopped importer source, stable IDs,
atomic same-filesystem rename, truthful file and directory syncs, and ordered,
atomic RocksDB recovery batches. The proof excludes torn native records,
out-of-band changes, unavailable storage and permanent loss of progress.
The age of a marker alone never authorizes replay of later entries.

`bootstrap_crash_prefix` in `raft-host/verification/bootstrap_prefix.rs` connects
the 48 local history creation cuts through allocation removal to that proof.
The controller chooses one regular creation record. Under the lease,
`log_ownership::inspect` calls `data_source` and `journal_source`. Both use
`publication`. A canonical name requires inspection even when creation is
allowed. A missing name permits preparation only with authority and no
dependent state. The next step for a matching direct founder is as follows.

| Last surviving publication | Action |
| --- | --- |
| No intent | Require explicit creation |
| `ADOPTING` | Resume initialization with the recorded IDs, even if the private batch is complete |
| `CURRENT` | Validate the generation and bind any missing schema at zero before preparing the journal |
| Founder allocation | Check its binding and retain its group when rebuilding the private journal |
| Journal directory | Inspect its header and keep its native ID, including after allocation removal |

The proof permits a different ID draw on retry. Every finite sequence of
interrupted retries preserves the selected IDs. Six surviving logical steps
suffice from an empty path with creation permission. The final pair carries
the chosen IDs, settings, native pin and applied founding entry, and the next
open admits that pair.
`no_mixed_publication` also checks inconsistent observations, including a
schema missing after the journal rename and history at position zero.
No user operation is acknowledged during these cuts. The adapters still own
strict decoding, exclusive leases, safe staging cleanup and the actual barriers.
Real crashes check those operations, RocksDB recovery, subsequent cutoffs and
learner installation.

## Message delivery

Transport exchanges owned, bounded messages with configured peers. Delivery may
fail, duplicate, reorder or lose a response. Replies must match the pending
owner and transaction identity. Execution uses fresh stream leases and exact
sequence receipts; prepare and completion bind the frozen descriptor.

The deployment assumes trusted peers and non-Byzantine components. Identity
checks are not cryptographic authentication. SRPC supplies actual delivery and
pending-call cancellation. A deadline bounds a wait, not the remote effect's
lifetime. Safety does not assume eventual delivery. Completion additionally
requires an available authority, functioning storage and eventual delivery.

A client can retry a definite abort as a new attempt. It cannot rerun the body
after saved Commit or Unknown. It resolves the existing transaction ID or
repeats the exact gateway request instead.

## Migration storage and time

Migration uses `mako_sharding::transfer::RawStore` and `storage::Source`.
Ordered scans return the exact next row, and explicit EOF certifies the remaining
range's absence. Successful raw mutations change only the requested cell;
definite errors preserve the selected window. Admission and completed drain
supply exclusion for that window, not for unrelated ranges.

An internal metadata or row write binds its single-owner descriptor to the
original worker's permit before Begin. A lost journal reply closes admission
while that worker resolves the same ID. An outstanding proposal can still take
effect until it applies, is durably displaced, or an applied higher term rules
it out. A missing registration is a definite non-write only after that check
and successful unprepared cleanup.

The worker can observe an irrevocable decision and completion in the applied
prefix on a follower. Only a leader that passes a fresh barrier can compete to
save Abort for an undecided registration or complete the saved decision. The
successor's matching Complete leaves native publication to the original worker
if it still owns the rows. Recovery never submits another mutation or Commit
decision. Inconsistent journal evidence, failed installation or unconfirmed
cleanup still fence the shard. Metadata can return Unknown. The raw row
callback permits only a definite effect or no effect, so it must stop the
process in that case. Ordinary prepared transactions retain their native
protection and migration pin on Unknown.

Durable migration restores control state together with rows and prepared
protection. The older standalone metadata inspection path does not provide
application recovery or serving authority.

A timestamp proposal must be positive, encodable and greater than its read
dependencies. Allocation cannot wrap. The distributed row/redo timestamp is
separate from Raft position, routing generation, transaction ID and cache HLC.

## Rust RocksDB facade contract

`mako-rocksdb::backend` assumes a session records point, absence and range
observations and sees its staged writes. All current reads require the
global lock barrier and validation. `Backend::begin_read` uses the read-only
driver for DB point reads and batches. Mutations and explicit commits use
logged 2PC. An embedded single-journal transaction can acknowledge after
the OS write. A synchronous commit also waits for a disk barrier covering
the entire preceding prefix. Abort must release unprepared protection or
report uncertainty and retain the stream. Resolution must use the saved identity,
finish every participant and never reexecute the body. Production uses the
runtime coordinator, not the storage adapter's local transaction entry point.

The upper gate tests facade state, option rejection, binary keys, CF ownership,
ordered atomic batches, poisoning, rollback and Drop, iterator bounds and
explicit overflow errors, and unknown-result identities without native backends.
The in-memory model is a test adapter, not a proof of engine serializability.
Separate native tests cover both storage modes, affine thread ownership,
cross-shard conflicts, migration routing, both local sync choices, synchronous
Raft logs, torn WAL tails, lost commit replies and saved-ID resolution after
a process crash. The existing OCC
and 2PC proofs continue to cover protocol policy; the facade adds no new protocol.

## Evidence and remaining trust

| Decision or contract | Production mapping | Evidence |
| --- | --- | --- |
| OCC + 2PC state | `sto-core/src/protocol/verified/two_phase.rs` | Full core verification and semantic negative controls |
| Coordinator effect order | `sto-core/src/protocol/commit.rs`, runtime `client.rs::NativeEffects` | Production driver under lock, prepare, decision and completion faults |
| Immutable journal transitions | `sto-core/src/protocol/journal.rs` | Changed intent/descriptor rejection, duplicate decisions, restart bytes and completion row oracles |
| Numbered transaction retention | `sto-core/src/protocol/verified/sessions.rs`, `protocol/sessions.rs`, runtime `application/session.rs` | Inductive verification, semantic controls, delayed packets, native batch faults and replica recovery |
| Lease and execution admission | Core and ordinary `admission.rs`, generic `participant::Lane` | Core proof plus changed-payload, retired-lease and delayed-request scenarios |
| Serializability composition | Frozen reads/writes and row/predicate storage contract | Exhaustive small histories with independent serial-order oracle; focused native write-skew tests |
| Prepared physical lifetime | Runtime `prepared.rs`, `receiver.rs`, owned native API | Native listener teardown, late message, migration pin, restart and saved-decision regressions |
| Authoritative journal and replay | Runtime `log.rs`, `log/materialization.rs` | Separate RocksDB and Raft checks; native checkpoint, restart, prepared failover and receipt recovery |
| Resumable creation | `raft-host/src/bootstrap_core.rs`, `sto-rocksdb/src/creation_core.rs`, runtime `log_ownership.rs`, `node/group.rs`, MongoDB `storage/backend/raft.rs` | Verus restart induction, local publication prefixes, negative controls and real process stops in `mako-rocksdb/tests/journal/bootstrap.rs` and `history.rs` |
| Delivery and discovery | `remote.rs`, gateway SDK, runtime `rpc.rs` | Deterministic delivery faults and separate real SRPC/runtime tests |
| Sharding/migration effects | Existing protocol actors, storage host and native migration adapter | Production Verus proofs, semantic controls, ordered byte/absence oracles and native migration tests |

The old local callback coordinator remains in the native component API and its
component tests. The distributed runtime and gateway use the new commit driver;
they do not call the old post-install logging sequence. Compatibility component
proofs remain in the core gate but do not replace verification of the new path.

Source audits check the production call mappings and reject proof escapes.
Dependency audits check both the selected Cargo graph and emitted artifacts.
The upper gate verifies the complete production crates. Single-function
controls can load smaller crate roots built from the original module
declarations. Each control changes one site in a private tree and must
produce a semantic rejection of the targeted function. Compiler errors and
resource limits fail the check.

Both full crash-prefix proofs run in the 300-second upper job. The extended
proof job runs `bash ci/upper.sh --extended-controls --cpus 4`. It verifies the
unmodified target module in each smaller root, repeats both full proofs and
checks 13 checkpoint and 20 bootstrap mutations. The scheduler test checks
that the two jobs cover each mutation exactly once.
C/C++ compilers are disabled in the fast gate. These checks support
correspondence; they do not prove the trusted physical adapters, journal
implementation, RPC transport or Rust runtime as a whole.

## Production module ownership

The clock, generic protocol driver and verified transaction decisions belong to
`sto-core`. The `protocol` feature compiles the driver and canonical verified
modules. Node effects and sharding-specific gateway policy belong to
`mako-runtime`; storage transaction wrappers depend only on STO contracts.
The upper gate compiles the canonical gateway source without the runtime's
service dependencies and shares its regression cases with the runtime suite.

Checkpoint log trimming is verified at `raft-core/src/retention.rs` and consumed
by `raft-host`, which has no STO dependency. The proof allows application to
advance while a checkpoint is being sealed. At publication the frozen cut must
still match the journal prefix and lie between the old snapshot and the
applied position. For any subsequent committed endpoint, replay from the
frozen state over the shortened sequence returns the same state and query
answers. The tail keeps its absolute positions, including uncommitted entries.
The adapter establishes the cut, computes the cumulative fingerprints, syncs
the image and atomically persists the reference with the range deletion.
Before submitting the batch, the journal checks that the selector precedes
the exact deletion range. After the durability barrier it reads back the
selected index, term and image name. Both writers pass that evidence and
the operation offsets to the verified trim rule before retiring files or
pruning working receipts. The source audit checks the order of the adapter
calls. Process crash and storage tests cover the underlying I/O assumptions.

`Verified::replay` uses `retention::checkpoint_replay` for direct, Raft and
offline recovery. A working store behind the selected cut needs the image.
At the cut it must still compare the two states. A store ahead of the cut
continues from its own authenticated position. `checkpoint_crash_prefix`
allows a crash at any write, including after the reference rename and before
the selector batch. It proves that a usable plan reconstructs the exact
committed prefix, including every reply covered by an earlier durable write.
This relies on monotone commits, atomic selection and trim, and the host
binding its image and working state to the same history under lease.
Missing or mismatched selected images fail closed. A durable reference alone
cannot change the selected cut.

For the direct writer, the retention policy also requires both application
and WAL durability before eviction. Its count and byte checks admit an
oversized command only in isolation. The handoff lemma proves replay
equivalence for any split into a journal prefix and an equal cached suffix.
The adapter supplies that suffix from the same open handle, in order, and
checks continuity and the reconstructed cumulative receipt. The allocation
accounting, wakeups, RocksDB iterator, WAL barrier and receipt point reads
remain trusted and have concrete tests.

For embedded local writes, `verified::recovery::local_transaction` excludes
controls and multi-owner votes. `retention::defer_sync` also requires an
unshared voter and a bound application. The journal hands the complete batch
to the OS before applying it. A process stop retains that prefix. A successful
sync covers all preceding completed transactions. A machine stop can discard
only a suffix after the last disk barrier. `retention::wal_rotation` shows
that independent file cuts preserve a prefix when the previous file was
forced before the next append. `retention::local_recovery` proves
replay from every covered row receipt, including zero, yields the same state
and query results as replay from the seed. `commit_history` checks decision
stability across such a cut and exact effects for the surviving prefix.
Replicated groups and transactions across independent journals still require
disk persistence before applying each record. For that ordering,
`commit_history::independent_row_cuts` shows that participants recovered
at different positions cannot have conflicting final outcomes.

The journal adapter forces the current WAL before rotating a full memtable.
While a checkpoint worker may switch WALs, appends use synchronous writes.
The direct writer forces session open, close, expiry, configuration, touch,
seal and saved replies, history settings and marks, and checkpoint policy
changes in the journal. The same rule covers each independent-shard vote
and decision. All of these effects can be replayed from an earlier working
receipt. None requires an SST for each record.

The trusted row adapter forces the journal before atomically publishing
rows and metadata. It serializes unlogged batches with row flushes. This
relies on RocksDB's ordered write queue checking memtable switches before
the next write, arena accounting across families, and disabled destructor
and automatic error-recovery flushes. Native tests cross the switch threshold
in one batch and inject a failing barrier. These arguments assume successful
syncs persist the preceding bytes and an interrupted WAL ends in a prefix
that may include part of the next record. Recovery rejects interior
corruption, gaps and divergent history.

| Local operation | What can wait and why |
|---|---|
| Bind after bootstrap or replay | Drain synchronous row WAL batches and queued switches before enabling WAL-free writes. |
| Row pressure, new family, explicit or cold flush | The next write after 32 MiB of allocated arenas across families drains the journal and rows under the row lock. A single batch can cross this threshold. Family creation also serializes a possible native switch. |
| Checkpoint and trimming | Freeze forces the journal, flushes rows and receipts together and excludes writes through capture. With the memtables drained, the non-2PC RocksDB checkpoint uses `u64::MAX` to skip its implicit second flush. Sync the image before selecting it. Force the selector and trim before pruning working receipts and flushing the updated boundary. |
| Handoff and clean close | Force through the applied index, materialize queued batches and drain dirty rows before retiring the binding and restoring synchronous row writes. Shutdown joins an active checkpoint worker and requests cancellation before joining native workers. |
| Manual range compaction | Drain and register the operation under the row lock, then release it for the rewrite. Until the last operation returns, force the journal before each overlapping batch enters RocksDB because the native call can flush internally. |

Explicit row flushes and the flush inside manual compaction set
`allow_write_stall`. This skips the predicted-stall wait across families,
including empty ones. It does not skip completion of a synchronous flush.
Local rows allow three background jobs, one flush and up to two compactions
under pressure. The pinned RocksDB schedules extra compaction capacity by
eight metadata L0 files with the default trigger of four. Slowdown at 20
and stopping at 36 still apply to writes across the DB, as do the native
memtable and pending-byte limits. These are backpressure thresholds. Work
already in progress can overshoot them.

Appends can wait for ring capacity or eviction sync before the direct
writer lock. They then contend with checkpoint freeze and selection.
Inside the lock, WAL writes, a forced sync, rotation at 32 MiB of active
journal memory, row pressure and native write stalls can all block.
The required journal switch skips predicted stalls but still does file
I/O. The optional checkpoint rotation instead lets one worker wait for
the journal's own compaction. Requests coalesce while it waits and
appends use synchronous WAL writes. Bypassing that wait could create
enough small journal files to stop writes. A structural journal flush
or close joins this worker. Receipt pruning after selection runs outside
the direct writer lock but takes the application gate. Hashing and
compacting the private checkpoint run outside both locks.

None of these waits has a wall-clock bound. A saturated worker pool,
stopped writes or slow I/O can delay a whole group. Native cancellation
cannot interrupt an in-flight filesystem call or callback.

The obsolete scalar coordinator
remains a historical proof/test target under `sto-core/verification`, outside
production exports. Its four negative controls remain in the gate. This
separation does not claim a Verus proof of all STO code.

### Separate manager authority

The same verified migration coordinator runs behind the manager host contract.
The host assumes atomic metadata batches, ordered local/Raft application, fresh
quorum read barriers and non-Byzantine peer RPC. The source correspondence audit
includes the manager driver and metadata state machine. These checks do not
prove SRPC, RocksDB, Raft or the adapter's memory/concurrency implementation.
Manager revision and receipt checks, checkpoint identity/corruption, process
restart, partitions and retained Commit recovery have concrete integration tests.
Data shards continue to enforce the existing ownership, range-drain and prepared
transaction obligations independently of cached manager routing.


### Dynamic logical membership

The production `src/cluster/registry.rs` decisions share their source with the
Verus target. Postconditions check monotone, bounded identity allocation;
Joining readiness before activation; role admission by phase; Active migration
destinations; removal only after ownership/migration clearance; and retirement
only with closed admission, drained epochs, completed participants and completed
coordinator decisions. Version equality requires identical publication content.
Joining cancellation requires that the identity never activated. These scalar
contracts do not prove the entire replicated registry or its Rust concurrency.

The trusted runtime adapter supplies durable CAS, nonce/intent receipts, atomic
publication and admission cuts, recovery journal observations, and delivery of
saved decisions. Manager metadata and registry revisions are distinct so a
membership write cannot silently replace the migration coordinator's metadata
writer. New data terms obtain fresh registry authority before new admission;
notifications alone cannot certify a term. Fixed participant descriptors and
retained range protections remain the transaction layer's responsibility.

The upper gate includes engine-free lifecycle scenarios and four semantic
mutants for admission, ownership, participant completion and publication order.
Concrete tests separately cover bootstrap-one growth, embedded API discovery,
gateway forwarding, prepared removal refusal, independent retirement progress,
checkpoint/restart, stale writer/publication rejection, manager Raft failover,
and an added replicated shard losing its leader while the manager is offline.
Reference-table equality and non-Byzantine control RPC remain assumptions.

### Live replica configuration

A manager receipt authorizes one serialized replica change for a permanent shard
and group. Admission requires an Active/Draining shard, no pending same-shard
operation and matching configuration index. Completion requires a strictly newer
committed configuration with the requested member state. Production helpers in
`mako-sharding::registry` have exact Verus postconditions and semantic negative
controls. Manager persistence, Raft classification, transport and endpoint
publication remain trusted effects with separate integration tests.

Raft assumes non-Byzantine peers: only committed voters emit candidate/leader
traffic, configuration indices never regress, and removed IDs never return.
A newer index can authorize catch-up traffic from an unfamiliar voter; it cannot
install membership or supply read/quorum credit. The host must still validate
term, group, initial data identity and message shape. The dynamic component
refinement below proves consensus safety under those adapter contracts; it does
not prove non-Byzantine behavior or message authentication itself.

The separate component target now verifies physical send selection and the
stable-identity snapshot/recovery transitions. Its command interpretation is
parametric: cloning and encoding/decoding must preserve the same value and voter
change on every replica; the snapshot prefix must be the durable committed
prefix at the selected boundary. The host sends voters and learners batches
bounded by `BATCH_ENTRIES` and `BATCH_BYTES`. Voters used a limit of one before,
which kept them on the unconditional branch of the send theorem. The batched
branch requires a positive entry limit, asserted at compile time.
The physical commit rule uses current voter identities and authenticated reply
credit. These local correspondence results do not yet complete the arbitrary
message-history composition; that remains an open obligation in the proof plan.

The manager checks a proposed change against an authoritative report before
writing an intent. The direct first add and later proposals also validate the
change before queueing, then check the term, index and transition again under
journal ownership. Permanent errors carry an invalid-argument reason. A
catch-up gap or pending change can be retried. Losing a reply after admission
still leaves the outcome unknown.

Server addresses use the single IPv4 parser in `crates/replica_address.rs`
before comparisons, nonce lookup, reservation or journal creation. The limit
of 256 counts server IDs, including removed IDs. A completed membership removal
releases its addresses from the current directory. A registry publication
that shrinks a directory must preserve group identity and include completed
removal receipts newer than the reader's view. Logical shard tombstones and
exact request receipts remain durable.

`ReplicaStatus` contains local health, contact age, the known leader and
committed transaction addresses. The ordinary request uses the published
observation, including during a slow sync. See [host contact expiry](../dev/raft_live_membership.md#host-api-and-ordering).
`discover_leader` accepts directory hints only from a matching owner and
group with durable receipts. `ConfirmLeader` runs on a bounded worker and
requires a fresh applied read barrier. The owner, group, term and health
must still match and the returned configuration must be covered by the
barrier. These wire additions require upgrading clients and servers together.
The gateway keeps the confirmed directory across calls. Each attempt uses
one discovery, with up to 256 distinct status probes and a 500 ms cap per
discovery RPC. A standalone GET may rediscover the leader after interruption.
Setup, discovery and retries share the original call deadline. Retries keep
the number and route. On exhaustion the SDK can consume only a pending GET.
Status and confirmation use separate SRPC connections from application
requests so cancelling a probe cannot cancel a concurrent write.

Transaction attempts pin their participant. Historical recovery adds current
same-owner replica endpoints without modifying the frozen 2PC descriptor.
A failed discovery or RPC preserves Unknown and retained prepare protection.
It never chooses Abort or discards a saved Commit.

## Conditional completion and reconciliation

`verified::progress` proves that fair successful completion delivery after a
saved terminal decision reaches a finite point where all fixed participants are
finished. Durable outcomes never reopen; the proof combines eventual progress
for each member without assuming simultaneous replies or a finite retry bound.
Crashes and lost replies may stutter. The fairness premise requires stable
authority, eventual storage/transport success and continued retry scheduling.
A timeout never establishes Abort, and permanent failures need not terminate.

`verified::range_progress` proves later admissions cannot add pins to a captured
epoch cut. If every earlier pin eventually resolves and is actually released,
the cut eventually drains despite unlimited later admissions. Prepared or
uncertain pins are not discarded to establish this result.

`transaction_progress_bridge` connects durable transaction completion to the
existing source/service migration liveness theorem. Each retained transaction
must eventually obtain a saved decision; physical install/reconstruction must
eventually settle after journal completion. These are distinct events. The
manager theorem additionally retains its reachable recovery state, finite frozen
image, submitted I/O, authentic receipt and fair delivery contracts. It derives
eventual administrative completion and the required physical cleanup. Concrete
timers, retries, RPC, filesystem progress and recovery projection remain adapter
obligations, rather than unconditional whole-process liveness claims.

## Read-only historical access

`Backend::pin_snapshot` captures an HLC and the routing generation without
keeping a worker lane. `Session::bind_snapshot` restricts a fresh attempt to
historical reads and rollback. Native `Transaction::set_read_snapshot` retains
the same registration as the handle and its `ReadOptions` copies. The runtime
checks age and authority before and after a read and between scan pages.
The facade refuses snapshot options inside read/write transactions. Runtime
participants reject writes, locking and preparation once historical access
starts, and reject historical access after writes or locking.
A snapshot never votes Yes based on uncertified historical observations.

`CommitLog::snapshot_get/snapshot_scan` delegate to
`PersistentApplication::snapshot_get/snapshot_scan`. They must return the newest
available committed version at or below the HLC, excluding private writes and
uncompleted prepares. A single-shard commit can still change a read at an
earlier captured bound on a key whose head precedes that commit. LocalLog
and ReplicatedLog flush committed materialization before reading RocksDB.

A row has one version per raw key and HLC in its timestamped data family.
The comparator sorts keys bytewise and times in descending unsigned tuple
order (physical microseconds, logical counter, origin). Both the point read
and iterator select the greatest visible HLC at or below the requested time.
A tagged deletion participates in selection, count changes and OCC validation.
Scans filter deletions after selection and before counting output rows. The
predicate dependency still covers deleted keys and keys beyond the result limit.

On a logged database backed by RocksDB, including its replicas, the leader orders
a nondecreasing cutoff through the log. `choose_cutoff` limits advances by
the history window, the oldest live snapshot and the strict predecessor of
the oldest unfinished vote. A historical attempt releases ordinary write
admission once it can only read and roll back. Its lease protects the chosen
HLC until release, expiry or loss of authority. A read below the applied
cutoff or through an expired lease returns `SnapshotTooOld`. Discard the
traversal if any page fails.

Each database in a group chooses its cutoff with this same rule. A shared
command has one member ID, one position in the shared journal and a dense
position within that member. The cumulative receipt hashes the envelope
at the shared position. The data and its native mark use the member's
position. Before replay, each checkpoint image must name its own member
and fit the shared prefix. `routed_receipt` checks those coordinates and
`latest_change` rejects a later command hidden by an older receipt, even
when only settings changed. Each collector pass releases the member's
admission gate before proceeding to the next member.

With Masstree, snapshot points and scans flush the committed batch and use
the timestamped RocksDB rows. The current in-memory value alone cannot
answer a historical lookup. Ordered cleanup flushes through the predecessor
before persisting a new mark. Both the durable store and the live worker
must have released reservations. The collector visits native rows outside
admission and detaches history strictly behind the anchor, including on a
cold key. A native deletion can remain as an internal visibility boundary.
On replacement, rebuild the live trees from the new image. Overlaying its
rows could leave an old head present after its delete was reclaimed.
Only an authenticated same-tip restore can reuse live tables and leases.

For all three adapters, including the in-memory model, replay behind the
head requires evidence of the exact version. Equality covers the HLC,
writer term and optional bytes. Empty bytes differ from a deletion. A
conflict at a retained timestamp is corruption.

The row store batches the cutoff with the log receipt and clock. The cutoff
applies to reads and votes immediately. A MANIFEST edit can survive a lost
memtable. While bound to a local journal the row adapter tracks both the
latest cutoff and the one covered by a successful atomic flush. A failed
barrier or flush cannot advance coverage. The collector caps each sweep at
the covered cutoff and keeps newer families pending. After receipt pruning
the local checkpoint worker retries those families outside the index,
application and row locks. Otherwise repeated hot cuts could compact under
a stale low until the next logical advance. The hourly cold flush also
revisits pending families even if there is no further cutoff change.
The per-family MANIFEST edits run outside the row lock. Other row stores retain their
WAL barrier before publication. Each threshold may lag the durable cutoff's
successor and cannot pass it. Open and checkpoint installation catch up
outstanding edits.

Earlier versions are eligible for compaction. For each key the engine keeps
every newer version and the newest version at or below the cutoff. If the
latter is a delete, the marker and its predecessors may all disappear. New
writes must exceed the database cutoff even when no row remains. See the
[history window and snapshot age](../mako-book.md#history-retention-on-rocksdb)
for clock behavior and the timing of physical cleanup.

Each logged shard chooses its own cutoff. A first vote, including a
read-only participant's vote, must strictly exceed that shard's applied
cutoff. A successful 2PC commit has such a vote from every participant.
The final admission pause queues new coordinators and new incoming
transactions. Existing participants can still prepare and finish.

A sharded historical read registers the same HLC on every shard touched.
The shard's read barrier settles earlier terms. Under the log gate
`can_close` checks the floor, submitted prepares and unfinished votes
(including decided transactions awaiting Complete). If any vote through
the HLC could still install, the shard refuses the read. Otherwise it
closes that prefix to new votes and observes the HLC on its allocator.
The coordinator checks the elapsed time since capture against each
participant's current age limit again after receiving the replies. This
includes time spent in transit before a remote pin existed.
The closure needs only the lifetime of this authority. Subsequent checks
require the same leader registration and a live lease. Releasing an old
token cannot remove a new registration after restart. A lost release is
bounded by maximum age. Batch errors apply to every result and scan
preflight covers all grants before exposure of the first page.

Range pins still protect each operation. A routing change invalidates
prior handles. The frozen final copy forwards the source clock even at
empty EOF. The destination observes it before recording completion. Its
existing durable completion receipt supplies the earliest eligible HLC
for that grant, including after recovery. `grant_readable` rejects an
earlier HLC or a missing receipt. Migration moves current rows only.
Source history ages out locally under normal deletion rules and neither
shard imports the other's cutoff.

The executable `history_core` policy covers HLC ordering, lock and generation
checks, checked successor, first installation, exact replay and rejection.
Its Verus refinement preserves immutable prior versions and the maximum,
proves a decided reservation can always install, and proves selection and
tombstone suppression under the ordered-iterator contract. The old
10,30,20 example demonstrates what unrestricted insertion could change.
Induction over the certified transitions excludes that new 20 on the same key
after 30. Once a row's head reaches a query time, the proof also preserves
the selection and payload at that time through subsequent certified writes.
These results do not require globally increasing log timestamps.

The upper gate verifies these sources independently of RocksDB. The journal
proof excludes Prepare and Abort publication. Lock ownership, retention of
the exact redo across recovery, atomic writes, the codec, comparator and
iterator are adapter obligations. Isolated native tests cover binary bounds,
retained snapshots, replay, same-time conflicts, checkpoints and failover.

Canonical admission decisions reject changed routing generations, mixing
historical access with writes, and historical participants entering locking or
Prepare. An ungoverned handle uses `None` for its routing generation and can only
match another `None`. No closed timestamp or cross-shard repeatability guarantee
was added.


## Linked application recovery and admission

`verified/replica.rs` is executable production policy. Its private gate state
permits normal attempts only for a nonzero prepared term, permits a recovery
view only for its active recovery term, and cannot reopen after stop. Readiness
in an arbitrary transition history has a successful recovery witness. The
verified recovery driver orders pending-decision resolution, accounting reload,
sequencer repair and a final fresh authority check for the same term. Failures
cannot publish readiness.

The public RocksDB facade's `with_transaction_admission` creates a view sharing
the backend, family identity and unresolved-transaction set. It checks the
application callback after begin, before each operation and commit, and for every
historical read. `Session::authority` is the immutable authority of the actual
transaction's retained `CommitPermit`; it is not a sampled replica status or the
client stream term. The native backend forwards that value from the affine
transaction worker. Backend effects/proposals must retain their existing permit
fence. Under that contract, an application admission cannot authorize effects in
a different term. Cleanup and authoritative resolution remain available after
admission closes, and cleanup uncertainty is shared by all views.

Cloud's normal adapter installs the gate on its DB view and accounting handle.
Its lifecycle worker alone obtains a recovery view restricted to one term. It
closes admission, drains ordinary mutations under the operation lock, resolves
retained decisions and reloads accounting under that lock, then repairs
sequencers through the recovery view. Readiness is published only after the
verified driver succeeds. The recovery lifetime's destructor and the owner's
stop flag prevent subsequent admission on worker failure or shutdown. Poisoned
gate locks stop admission permanently.

The ordinary Rust callback and native adapters, mutex/atomic synchronization,
complete pending-decision enumeration, actual accounting/sequencer repair and
backend permit enforcement remain explicit contracts. Source checks identify
these call sites; native tests exercise the correspondence. A gate check is an
admission linearization point, not instantaneous cancellation of an operation
already admitted. Buffered results may still be consumed. No proof covers
external HTTP side effects, scheduling or panic-unwind execution itself.


## Dynamic Raft histories and production correspondence

`raft-core::history_composition::native_history_safe` derives election safety and
agreement on interpreted committed entries at any finite history cut. The history
may include arbitrary single-voter changes, message loss, duplication, delayed
replies, learner promotion, compaction, snapshot transfer and restart. Permanent
`u16` identities are used throughout; an ordinal in a current peer vector is not
a server identity. The fixed universe contains dormant identities, and removed
identities are never reused. The original fixed-membership theorem is retained.

Each visible component carries a checked local-action certificate, including its
exact input and output messages. `concrete_component_step` derives `RawNext` from
that certificate and earlier-send delivery; it does not assume `RawNext` or a
consensus-safety invariant. Batches refine to ordered per-entry actions, preserving
both user-command meaning and configuration changes. Exact equal-state cuts are
removed before invoking the pinned arbitrary-history safety theorem. The final
projection refers to actual core term, role, permanent ID, commit index and log.

These certificates are derived from the production functions' physical effect
postconditions. The following table is the reviewed host-to-proof mapping. Source
checks and fingerprints detect mapping drift; they do not turn the ordinary Rust
adapter into a verified function.

| Production transition or output | Concrete correspondence |
|---|---|
| `new`, `set_identity`, initial `configure` | `membership_coupling::fresh_image`, `initial_configuration_refines` |
| `append_local`, membership proposal policy | `concrete_append_refines`, host `admitted_proposal_refines`; current-term commit and one pending voter change |
| Move of a sole voter | `readdress_recovery` follows the election, keeps the entire log including any uncommitted commands, and commits the new address entry under one vote. The pending scan excludes an unresolved membership entry |
| First learner on the direct path | `handoff_recovery`, `may_request_first` and `may_bind_first` require a healthy sole leader with no learners or removed members. The request must name the current membership index even after a move. Both addresses are required and a published pair must match |
| `request_vote_effect` through both dispatch entry points | `concrete_vote_refines`; durable term/vote, candidate-log check and exact reply |
| `start_election`, `election_settle` | `election_refinement`; distinct permanent-ID grants, winning quorum, higher-term or failed settlement |
| `append_entries_effect`, `append_scan::first_conflict` | `concrete_batch_refines`, `concrete_empty_or_rejected`; contiguous payloads, committed-prefix preservation and bounded acknowledgement |
| `heartbeat_tick` entry copies | `send_refinement::concrete_send_refines`; actual source positions, header, term and command meaning |
| Voter batches of any length | `voter_batch_refinement::tick_batches` proves consecutive entries, exact end and matching previous term. Both `step_checked` and `step_from_member` export the exact persistence note used by `accepted_batch_is_saved`. The audit checks that the host saves the note before it answers |
| Pending voter appends | `recorded` ties each tick send to its occupied slot by peer, term, round, previous index and end. `record_send` preserves earlier slots. `credit_for_send` connects the slot to `credit_within`, bounding match credit by that send's actual end |
| Promotion readiness | `membership_core::learner_ready`: never ready when `needs_snapshot` holds, at any gap. The host supplies the compacted index, including the cut of a checkpoint in progress. `confirms_append` keeps an installing learner silent |
| Learner catch-up and outgoing-peer notification | Executable `send_capture::capture` and `notice`, then `capture_refines`; successful capture is required when eligible |
| A retired voter's commit report on a refused vote | `membership_coupling::share_commit_refines` and `learn_commit_refines` bind the durable position and term to the pinned `ShareCommit` and `LearnCommit` actions. Only the commit index advances |
| Append/snapshot replies and commit advance | `response_refinement`; only current-term accepted prefixes earn credit, and actual current-voter quorum establishes commit |
| Global `observe_term` before tag handling | `term_refinement::observation_refines`; higher terms step down even after a request tag retires |
| Snapshot send/contact/install/already-covered acknowledgement | `send_refinement`, `snapshot_refinement`; replacement or retained suffix, exact boundary, contact before install |
| Committed membership application and learner-only metadata | `install_voters`, `concrete_installation_refines`, `metadata_installation_refines`; stable-ID progress, durable vote preserved, removed leader steps down |
| Snapshot configuration replay, compaction and restart | `configuration_replay`, `checkpoint_preserves_image`, `recovered_image`; ordered configuration changes and exact saved term/vote/log |

A failed/contact-only snapshot reply is a term notice with zero certified commit
prefix, represented by the pinned model's `ShareCommit(0,0)`. Chunk receipts are
not installation acknowledgements. Snapshot transport reports successful install
only after the final durable stage; an already-covered boundary can acknowledge
that boundary. A covered reply requires a matching cumulative fingerprint.
For replication it credits at most the end of its own request and cannot
confirm membership installation. On a vote RPC, the candidate checks the
peer and campaign against its current voter set and term. Its own saved
pending change must remove that peer and retain the candidate. The report
provides no vote, match credit or read authority. The host persists the
commit before applying membership and starting another election.
A compacted-prefix hint only redirects the next probe. A full
follower's pressure reply carries its term and grants zero replication credit,
even if it persisted an inherited prefix and an election no-op. The leader
halves the entry count of a multi-entry voter batch on pressure. A successful
retry can then confirm the election entry independently of a later write.
Learners may receive log data but do not count in voter quorums.

The receiver finishes local creation before starting its listener. Before
publishing the first checkpoint, both sender and receiver sync the generation,
the `checkpoints` directory and the journal root that names it. The base and
its `images` directory are created under the staged journal root, which is
synced before publication. Growth tests pause an acknowledged file transfer,
commit a write on the leader, then require the learner to replay past the cut.

The remaining boundary contracts are explicit:

- **Serialized host effects.** A host owns one core; its handlers, membership scan,
  configuration installation and reply credit are ordered. One batch can produce
  several abstract components without another handler interleaving. Campaign
  arrays preserve peer/reply correspondence, and retained progress belongs to the
  same permanent peer and term. The adapter supplies the facts consumed by the
  verified policies and physical-effect bridges.
- **Durable publication.** Outputs and success receipts follow the atomic durable
  record. Failed persistence stops service. Restore returns the last complete
  term/vote/log/commit/configuration image; it cannot erase an earlier vote after
  voter removal. Snapshot images represent the exact committed prefix and decoded
  configuration history, and are installed before a successful final receipt.
- **Identity and causality.** Non-Byzantine, identity-preserving transport delivers
  only messages emitted earlier by that peer, with exact payload and destination.
  It may drop, delay or repeat them. Host tags bind replies to the original send.
  The host discards replies from retired membership generations, including
  their terms. It checks the active append slot's term and round before
  processing the response. Batch splitting
  preserves the same contiguous entries at both ends.
- **Representation.** Cloning and wire/storage codecs preserve command meaning,
  entry order, terms and configuration descriptors. The interpretation maps voter
  changes to the pinned model's configuration-change entry (whose value is zero).
  Equality of actual user payloads additionally requires an injective user-command
  interpretation. Address metadata and serialized descriptor bytes are not proved
  equal merely because their voter-set projections agree.
- **Bootstrap.** Every group uses one initial configuration and data identity;
  nodes start from the corresponding initial state or a previously durable cut.
  Admission/descriptor checks enforce serialized one-member transitions, valid
  nonempty voter sets, current-term learner acknowledgements within the election
  timeout measured from RPC start, bounded entry and byte gaps at admission,
  no snapshot dependency at admission, and no identity reuse.
  Promotion preserves only the acknowledged prefix. The safety theorem permits
  a prefix shorter than the leader's log. The host supplies the observation
  time, prefix payload totals and snapshot state to the verified policy.

The theorem is consensus safety under these contracts. It does not verify RocksDB,
SRPC, the host queue/codec implementation, state-machine row application, dynamic
read-index linearizability or eventual election availability. Native component
regressions exercise those adapters separately. No new axiom or external body was
added; the core retains its preexisting `log.rs::blocks_for` trusted boundary.

Run `python3 scripts/raft_membership_proof.py --bootstrap`, then
`python3 scripts/raft_membership_proof.py --cpus 32 --timeout 600` inside the build
container. CI runs the same gate on four CPUs when Raft or its proofs change.
The gate reconstructs the checksum-pinned MIT-licensed source baseline plus five
reviewed patches, verifies the pure specification with `--no-cheating`, checks all
required concrete functions and host obligations, then requires semantic failures
from implementation and history mutants. The dependency's source archive is not
a trusted proof export. This gate remains separate from the 300-second upper check.
