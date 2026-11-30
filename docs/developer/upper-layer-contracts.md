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

`sto_core::protocol::commit` is the production coordinator driver. It composes those
transitions with adapter effects. Its complete function, serialization, journal
maps, exact-payload checks and runtime adapters are ordinary Rust. They are
covered by deterministic tests and native regressions, not claimed as
whole-function Verus proofs.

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

These provider and publication-ordering facts are adapter obligations. The new
range manager is ordinary Rust checked by local boundary, lifecycle and race
tests in the upper gate. It does not add a trusted Verus axiom or claim a proof
of the physical lock implementation. Storage-specific and recovery integration
tests check the real callback scopes for both engines.

## OCC storage contract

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

## Retained read-view contract

The optional participant capture/check capability supports the SQL work in
[the Turso plan](../plans/turso-sql.md). A capture retains one immutable view of
present rows, absence and ranges. Repeating capture cannot refresh it. The
adapter reports captured/current whole-view generations and storage epochs,
plus outstanding writers. Generations cannot wrap or decrease within an epoch.
Read writer reservations before the current generation and epoch, or provide an
equivalent atomic observation. Reading an old generation before a concurrently
released writer count can falsely certify a partial distributed installation.
A stale check returns false without destroying the reader. Own staged writes
make this initial capture/check operation invalid.

The verified `read_view::Round` requires all captures before any checks and all
successful checks before publication. It does not establish the native facts,
transport identity, topology completeness or snapshot lifetime. Native adapters
remain responsible for those facts; the runtime must bind every reply to the
same retained attempt and captured routing. The current Rocks implementation
passes concrete retained-view and forced metadata-race tests. The distributed
client now uses this capability explicitly through `capture_read_view`, binds
requests to their expected owner and existing attempt identity, and refuses
owners outside the captured set. Native KV sessions heartbeat the original
participants while idle. Runtime point operations and scan-page boundaries
also refresh all captured participants every five seconds, so continuous work
on one owner cannot expire another owner. Errors cannot refresh the snapshot.

A captured view with no private writes uses a separate read-only seal before the
normal durable prepare/decision protocol. Storage checks the no-writes condition
and freezes access. Prepare exports no row effects, and completion releases only
read bookkeeping after the saved decision. Current row-version validation would
incorrectly reject an otherwise valid historical read. Writing attempts retain
ordinary OCC validation. Clients that do not request capture keep their
commit-time validation behavior.

Masstree retains physical publication cuts over its native row history. A shared
Rust registry owns capture, catalog identity, at most 128 retained cuts and
writer facts. Its mutex covers admission and bookkeeping, not writer execution.
Native installation advances the shared publication counter once per row,
independent of the row's OCC version and distributed timestamp. Capture refuses
an installation until every installed row lock is physically released. A
pending uninstalled writer permits capture but prevents certification. Unknown
release fences the publication domain. Counter exhaustion refuses progress
before wrap.

The native retention floor preserves every version needed by the oldest cut,
including local writes and initial absence. Snapshot reads retain the original
OCC versions; a writer still validates those observations. Read-only sealing
does not validate old rows against later commits. Exported views share their
original pin and use one lazily attached, bounded worker lane per database.
The lane preserves native thread affinity after the original worker finishes.
Views reject foreign or subsequently created physical tables. Routing authority,
lease expiry and durable outcome ownership remain runtime obligations.

These capture and retention rules are trusted Rust/C++ adapter code, checked by
model histories and native tests. The source audit records the calls but does
not prove their semantics. The cut count is bounded; native row/key accounting
does not bound the bytes of retained value history.

SQL KV sessions carry an immutable physical table and byte-prefix scope. They
capture before exposing rows, acquire a Shared or Reserved claim before direct
mutations, and preserve Reserved ownership through ordinary writes and savepoint
rollback. Whole-table SQL admission uses an empty prefix and overlaps every
database in that table. Raw KV and Rocks sessions retain their existing policy.
The staging wrapper checks scope before private overlay access, including empty
scans. A scoped begin or successor with missing or changed metadata rolls back
the candidate; cleanup uncertainty keeps that candidate's identity.

Typed writer contention and capacity refusal leave the captured reader healthy.
They map to TryAgain, while a changed snapshot maps to Busy. Mode-aware successors
must acquire their final mode and prove equivalence with the completed source
before exposure. Active Shared writers can instead promote in their original
attempt, preserving private effects and read dependencies. Native histories
exercise these contracts and idle renewal; the source audit maps the calls to
the bounded reservation rules. Prefix checks and the native adapter remain
trusted Rust code, rather than new verified protocol decisions.

The bounded writer registry also supports provisional Shared-to-Reserved
promotion. It keeps one capacity slot, replaces the claim serial and preserves
the original origin and scope. Exact-token confirmation makes reversal invalid;
reversal restores Shared ownership and cannot release the original claim. A new
promotion allocates another serial. Provisional ownership cannot prepare or be
restored as a final durable claim. The verified decisions check mode, promotion
state, exact lease identity, lifetime and authority. The registry composes these
decisions with its bounded map and monotonic allocation.

Native promotion visits the original captured owners, reverts every provisional
success on typed refusal, then confirms all owners before exposing Reserved.
The participant records its replacement claim ID before replying. Unknown
promotion, reversal or confirmation poisons the original attempt; cleanup and
resolution never replay its rows. Pending promotion rejects new mutation and
locking. The existing admission elapsed-time budget includes confirmation reply
delivery, and ordinary maintenance renews the current claim ID. Final mode uses
the existing durable writer-claim record. Public KV staging changes its cached
mode only after success, preserving overlays and savepoints on typed refusal.

Native scoped captures now register owned readers in the bounded
reader-exclusion registry. Pending and Granted gates both reject new foreign
readers in overlapping table/prefix scopes. Existing readers keep their original
claims until every borrower has finished. The registry never expires a reader
by elapsed time. A gate can become Granted only when foreign readers have
drained; Pending cannot prepare. Same-origin readers and an exact completed
source capability are exempt. Source identities include the owner, registry
incarnation and a nonreused serial, so a replacement reader is not exempt.

Reader admission and writer reservations use one native mutex. A single shared
guard owns each reader claim, including repeated capture, exported views and
borrowed views. Close and lease expiry remove the registry's view reference;
they cannot release a claim while another borrower holds it. A locked participant
cannot serve application reads and releases its own guard at that transition.
Exports retain their guard independently. Native scope checks cover points,
ranges, scan pages, mutations and writer admission.

The exclusion request binding must supply confirmed completion, healthy authority, exact
Reserved ownership and physical-release facts; the decision proofs do not
establish those external facts. A source capability must come from an owned
completed view, retained while admission runs. Exported views and in-flight reads
must retain their reader claims. Recovery closes admission and existing reads,
restores final exclusion, and waits for older reader holders to drain. Restore
failure permanently closes admission. The native durable binding now restores
its gate and Reserved writer under one mutex. Pending exclusion cannot lock or
prepare. A new journal record and checkpoint tag preserve granted exclusion with
redo; older decoders reject these tags. Only confirmed physical completion
releases the gate and writer. Format and native binding tests cover these trusted
effects; the decision proofs do not establish storage persistence or concurrency.

Production exclusion requests now visit every original captured owner, including
owners after a typed Pending or Capacity reply. The participant checks its exact
live, final Reserved claim under the common writer/reader mutex. It owns each
Pending or Granted gate before replying. The client retains partial gates and
private effects on typed refusal; transport and authority failures poison the
original attempt. Reply delivery is included in the admission lease budget.

A SQL successor carries the original completed source's per-owner read lease
IDs and retains its source owner. Initial exclusion borrows the completed native
view before taking the admission mutex. The gate records that exact source.
Retries advance the existing gate without reopening a closed source or changing
its exemption. Public KV staging requests exclusion before consuming its writer,
so Pending preserves its overlay, savepoints and cursors. These adapter effects
have native histories and source correspondence checks; the decision proofs do
not establish the native completion facts supplied by the adapter.
The Turso frontend supplies pre-commit admission without consuming a retryable
explicit transaction. SQL now persists a fixed WAL or rollback policy in its
catalog header. Rollback writes reserve the namespace and request reader
exclusion before commit. A failed EXCLUSIVE keeps an existing reader's candidate;
read-only completion can keep Pending until the last reader closes. These SQL
lifetime bindings are covered by native histories, separately from the protocol
proofs. Database-wide policy changes still require a connection ownership
contract and remain disabled.

## Journal and authority contract

`journal::Journal` provides atomic transitions, authoritative lookup and an
explicit durability policy. Apply errors may follow persistence. An
acknowledgement means the requested exact record is saved under that policy.
Lookup must observe the current authority's prefix, not a stale follower's
absence of a decision.

- Begin binds the immutable coordinator descriptor.
- Prepare saves final row intents and any gateway receipt before Yes. It does
  not publish committed rows.
- Decide saves one immutable Commit or Abort at the coordinator. A trusted
  coordinator submits Commit only after all Yes votes. Its compare-and-set must
  serialize against recovery's attempt to choose Abort for a pending record.
- Complete records participant outcome and committed row effects together in
  persistent storage. Duplicate completion cannot repeat or change effects.

The descriptor fixes membership, leases, timestamp, recovery endpoints and
policy. Identity reuse with another descriptor or intent is rejected. Terminal
records are retained; reclamation requires a separate stale-request fence.

`CommitLog` requires `Journal`, so `MemoryLog`, `LocalLog` and `ReplicatedLog`
all supply the same journal contract directly. No missing implementation can
silently select an in-memory journal. `MemoryLog` is for tests, with an explicit
volatile opt-in for native fixtures. `LocalLog` and `ReplicatedLog` are typed
specializations of `mako_runtime::log::Log<C>` and share one command codec and
state machine with either `LocalHost` or Raft authority/read barriers. Both ordering drivers persist the
same RocksDB log format through `raft_store::journal`; a local append saves its
commit prefix atomically, while Raft controls that prefix through consensus.
Both adapters use a common RocksDB data image. Direct application persists every
committed effect immediately. Masstree keeps a full RAM image and batches the
same committed effects into RocksDB. The log covers any materialization gap.
Prepare remains private intent. A batch atomically writes rows, logical versions,
tombstones, protocol metadata, receipts, replay identities and its final durable
position. Logical transaction time is distinct from RocksDB STO's conflict
generation. Physical installation never reruns validation after Commit.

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
completion. Reads and no-change mutations need receipts too. A pending prepared
gateway operation must not execute again under a fresh transaction ID.

Raft consensus, RocksDB atomicity and their recovery are component obligations.
The upper tests supply journals that can acknowledge, refuse, persist before a
lost reply, or crash and restore owned bytes. They do not simulate consensus.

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

The storage host maps ambiguous raw installation or cleanup to fail-stop because
its callback contract has no Unknown variant. Transaction participants do have
Unknown and retain their native protection and migration pin. Durable migration
uses the selected synchronous LocalLog or ReplicatedLog and restores control
state together with rows and prepared protection. The older standalone metadata
inspection path does not provide application recovery or serving authority.

A timestamp proposal must be positive, encodable and greater than its read
dependencies. Allocation cannot wrap. The distributed row/redo timestamp is
separate from Raft position, routing generation, transaction ID and cache HLC.

## Rust RocksDB facade contract

`mako-rocksdb::backend` assumes a session records point, absence and range
observations, sees its staged writes, and commits through the existing global
write-lock barrier and durable 2PC. Abort must release unprepared protection or
report uncertainty and retain the stream. Resolution must use the saved identity,
finish every participant and never reexecute the body. Production uses the
runtime coordinator, not the storage adapter's local transaction entry point.

The upper gate tests facade state, option rejection, binary keys, CF ownership,
ordered atomic batches, poisoning, rollback and Drop, iterator bounds and
explicit overflow errors, and unknown-result identities without native backends.
The in-memory model is a test adapter, not a proof of engine serializability.
Separate native tests cover both storage modes, affine thread ownership,
cross-shard conflicts, migration routing, synchronous local/Raft logs, lost
commit replies and saved-ID resolution after a process crash. The existing OCC
and 2PC proofs continue to cover protocol policy; the facade adds no new protocol.

## Evidence and remaining trust

| Decision or contract | Production mapping | Evidence |
| --- | --- | --- |
| OCC + 2PC state | `sto-core/src/protocol/verified/two_phase.rs` | Full core verification and semantic negative controls |
| Coordinator effect order | `sto-core/src/protocol/commit.rs`, runtime `client.rs::NativeEffects` | Production driver under lock, prepare, decision and completion faults |
| Immutable journal transitions | `sto-core/src/protocol/journal.rs` | Changed intent/descriptor rejection, duplicate decisions, restart bytes and completion row oracles |
| Lease and execution admission | Core and ordinary `admission.rs`, generic `participant::Lane` | Core proof plus changed-payload, retired-lease and delayed-request scenarios |
| Serializability composition | Frozen reads/writes and row/predicate storage contract | Exhaustive small histories with independent serial-order oracle; focused native write-skew tests |
| Prepared physical lifetime | Runtime `prepared.rs`, `receiver.rs`, owned native API | Native listener teardown, late message, migration pin, restart and saved-decision regressions |
| Authoritative journal and replay | Runtime `log.rs`, `log/materialization.rs` | Separate RocksDB and Raft checks; native checkpoint, restart, prepared failover and receipt recovery |
| Delivery and discovery | `remote.rs`, gateway SDK, runtime `rpc.rs` | Deterministic delivery faults and separate real SRPC/runtime tests |
| Sharding/migration effects | Existing protocol actors, storage host and native migration adapter | Production Verus proofs, semantic controls, ordered byte/absence oracles and native migration tests |

The old local callback coordinator remains in the native component API and its
component tests. The distributed runtime and gateway use the new commit driver;
they do not call the old post-install logging sequence. Compatibility component
proofs remain in the core gate but do not replace verification of the new path.

Source audits check the production call mappings and reject proof escapes.
Dependency audits check both the selected Cargo graph and emitted artifacts.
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
by `raft-host`, which has no STO dependency. The obsolete scalar coordinator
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
term, group, initial data identity and message shape. Fixed-membership refinement
does not prove this dynamic host contract.

Transaction decisions use cached discovery during ordinary operation. Historical
recovery adds current same-owner replica endpoints without modifying the frozen
2PC descriptor. A failed discovery or RPC preserves Unknown and retained prepare
protection; it never chooses Abort or discards a saved Commit.

## Read-only historical access

`Backend::snapshot` captures an HLC and the routing generation without keeping a
worker lane. `Session::set_read_snapshot` restricts a fresh attempt to historical
reads and rollback. The facade refuses snapshot options inside read/write
transactions. Runtime participants reject writes, locking and preparation once
historical access starts, and reject historical access after writes or locking.
A snapshot never votes Yes based on uncertified historical observations.

`CommitLog::snapshot_get/snapshot_scan` delegate to
`PersistentApplication::snapshot_get/snapshot_scan`. They must return the newest
available committed version at or below the HLC, excluding private writes and
uncompleted prepares. There is no closed timestamp, repeatability or atomic
cross-shard visibility assumption. A late older completion may change a later
read. LocalLog and ReplicatedLog flush committed materialization before reading
RocksDB history. Current rows, historical versions, tombstones and the applied
prefix share one atomic batch. Replaying a version must preserve its payload.

Historical reads keep normal per-operation admission/range protection. Because
migration transfers latest rows, the runtime refuses handles after a routing
generation change. The API does not claim to transfer historical retention with
a range. This version never prunes history; a future GC policy must account for
snapshot options as well as handles and coordinate retention across shards.

The facade tests use model history without native engines. Isolated RocksDB
history tests check late commits, tombstones, replay and checkpoints. Native
API/runtime tests check the adapters, both engine modes, remote/Raft reads,
crash recovery and refusal to mix historical reads with writes. These are tests,
not new Verus proofs of historical storage or timestamp closure.
