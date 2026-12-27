# Shared Mako client transactions

This package owns the reusable session, error, transaction identity, outcome
types and affine runtime ownership extracted from `mako-rocksdb`. Its default dependency is `sto-core` with
the protocol feature. It does not build an engine, RPC transport or SQL frontend.

`mako-rocksdb` re-exports the existing public types and `backend::Session`.
Its `backend::Backend` retains column-family and write-option adaptation, so
existing downstream implementations keep their entry point.

The generic `Backend` contract describes shared coordinator resources. Enable
`rocksdb-engine` for `runtime::RuntimeBackend`, or `masstree-engine` for the
optional Masstree adapter. Share an `Arc<RuntimeBackend>` between KV clients and
`mako_rocksdb::DB::from_runtime_backend` handles. Sessions retain runtime ownership
until they finish, including when all API handles have been dropped.

Ordinary sessions retain the Rocks adapter's OCC semantics. Explicit
`capture_read_view` fixes a distributed snapshot before returning data. The
RocksDB and Masstree paths support this capability. Their SQL integration
histories cover concurrent writers, retained cursors, partial installation,
participant restart, Raft leader loss and migration. See the
[SQL qualification plan](../../docs/plans/turso-sql.md) for the completed
checkpoints and remaining recovery work.

`staged::StagedSession` captures that view and adds bounded private mutations
and nested savepoints. Begin it at the first storage access. `rollback_to`
keeps its mark and restores earlier effects; `release` removes its mark and
younger marks. Both retain original read dependencies. Scans merge surviving
private effects with the fixed view in either direction. Only commit flushes
the surviving mutations into the same native attempt. A failed commit consumes
the attempt; preserve its identity and resolve UnknownCommit without replay.
The SQL adapter maps these outcomes to statement and connection lifetimes.

The default private-state budget is 4,096 keys, 65,536 undo records, 1,024
savepoints and 32 MiB of charged data. Native commit checks its separate encoded
prepare limit. Rollback and release reclaim undo budget. These limits are not
a claim of SQLite's maximum database or transaction sizes.

`cursor` and `page` retain the transaction identity, private-write generation,
bounds and direction. A budget failure leaves the cursor at its previous
position. Writes and rollback invalidate old cursors; open a new cursor to
reseek. Default pages hold at most 128 rows and 1 MiB. EOF is explicit, and
successive pages can read more than the collection limit. Active and idle
sessions both keep unread participants alive.

`commit_retaining` and `rollback_retaining` can return a `RetainedSession` after
a confirmed outcome. Its reader keeps the original base and, after Commit, the
source's own effects. `begin_successor` opens a new captured, write-admitted
transaction only when the native provider establishes that its base equals that
completed view. The new attempt has its own identity, savepoints and bounded
cursor tokens. It does not copy or replay the old committed overlay.

Foreign publications return Busy, including changes that restore old values.
Pending writers return TryAgain. Both leave the original reader usable. A failed
candidate cleanup reports the candidate's identity; an uncertain source cannot
open a successor even after resolution. Opening a successor retains the original
runtime and SQL table scope. It does not reserve a database-wide writer lock.

`queued::QueuedSession` owns staged work on a command thread. Its typed tickets
implement `Future`, nonblocking polling and synchronous waiting. Retain a ticket
across yields; polling never resubmits its command. The bounded queue reports
Busy before accepting excess work. Page submission moves an owned cursor into
the ticket and restores it on queue refusal. Drop aborts uncommitted effects;
an accepted commit remains terminal even if its ticket is discarded. Preserve
the identity and use `resolve` for an uncertain completion.

Construct a queued transaction at first storage access. The SQL adapter currently
uses staged sessions directly and defers capture across BEGIN DEFERRED and empty
savepoints.
If a retained view loses a participant lease before Prepare, failed ordinary
cleanup saves an authoritative Abort and obtains terminal acknowledgements from
the original owners. An unavailable owner leaves UnknownCommit and keeps the
slot and snapshot pin fenced. `resolve` releases them after all required
acknowledgements arrive. Delayed requests cannot reopen the aborted attempt.
One owned cleanup worker retries pending outcomes in the background. It keeps
their slots fenced until resolution succeeds, and waits for the original
command owner to be joined before reclaiming a slot. Explicit resolution can
return Busy while that worker owns the same slot. Missing registrations and
unavailable authorities remain unresolved. Sessions and retained readers keep
the recovery worker alive after the original backend handle is dropped. The
experimental SQL adapter and its remaining compatibility gaps are described in
[sql/README.md](../../sql/README.md).

See the [SQL implementation plan](../../docs/plans/turso-sql.md).

`Backend::read_sql_metadata` is a connection-bootstrap operation for one
format-metadata key inside an explicit SQL scope. It checks SQL table ownership
and prefix bounds, reads through the ordinary distributed transaction path, and
returns the value and completed transaction ID only after commit. It creates no
SQL reader claim, connection lease or reusable view, so SQL reader exclusion does
not block this observation. Routing, migration, authority and uncertain completion
still apply. A failed completion exposes no value and keeps the original ID for
resolution. SQL row evaluation must continue through a certified SQL session.

`SqlScopes` describes a canonical collection of nonoverlapping catalog prefixes.
It permits at most 128 scopes and 1 MiB of aggregate prefix metadata. A point
must belong to one entry, and a scan must fit wholly inside one entry. Adjacent
prefixes do not authorize a combined scan. Construction rejects duplicate and
overlapping entries so that their distinct admission identities remain explicit.

`StagedSession::begin_sql_scopes` and `begin_connection_scopes` require the
provider to return that exact collection. They share one native attempt,
private overlay, savepoint history and completion across the collection.
Exported readers retain the same ownership; a successor with changed ownership
is aborted without changing the original reader. Existing single-scope providers
use the same path through the default methods.

`RuntimeBackend::begin_sql_scopes` validates every SQL-owned table before
starting one native attempt. Capture, exported readers and connection memberships
retain the exact collection. `sql_scope` reports a scope only for a singleton;
`sql_scopes` reports the complete set. Repeated capture cannot change the set;
use explicit `extend_catalog_scopes` to add exact catalog authorization.

`SqlWriteModes` assigns Shared or Reserved to each requested catalog. Admission
can cover a subset of the authorized collection. A typed refusal preserves all
previous modes and private effects. A weaker request retains an existing
reservation. Scalar `admit_write_mode` applies the mode to every authorized
catalog, while an ordinary staged mutation admits only its own catalog.
Savepoint rollback keeps admitted modes and exclusion gates.

Use `exclude_catalog_readers` or `exclude_catalog_connections` to select one
catalog. The older methods require a singleton and reject an ambiguous call
before changing any mode. Retained `begin_successor_catalogs` admits the complete
requested mode set before exposing the new candidate. Failed candidates clean
up under their own identities and leave the original reader usable.

Direct native sessions must acquire every new writer scope before their first
native mutation. Promotions of already held scopes remain possible afterward.
Staged sessions satisfy this ordering because they send their private mutations
only at completion. All catalogs share one prepare and decision per owner.

`Session::extend_catalog_scopes` and `StagedSession::extend_catalog_scopes`
add exact scopes under the same attempt and existing physical base. A successful
extension preserves every old scope; it cannot widen or replace a prefix.
`CatalogAdmission::Blocked` and `Capacity` preserve prior ownership, private rows,
writer modes, savepoints and cursor generations. Errors require cleanup under
the original transaction identity. The native provider checks SQL ownership of
every physical table before contacting participants.

Exports made before an extension keep their old scopes. New exports represent
the enlarged collection; repeated export within one generation shares its owner.
Every generation completes after the same physical outcome. Losing the terminal
reply permanently fails all generations, including after later resolution.

These contracts support the ongoing implementation of persistent ATTACH. Initial native
reader/writer collections, retained leases, prepare records, recovery and live
authorization extension are qualified. SQLite's per-database/per-alias snapshot
timing and SQL catalog routing still require implementation. An extension does
not refresh the captured base and does not imply that SQL ATTACH is complete.

`Session::validate_catalog_alias` checks authority before a caller reuses data
from an exact alias. The native provider verifies the handle and heartbeats
every original participant, preserving the captured snapshot and write modes.
This reaches owners that a metadata point read would miss. `StagedSession`
forwards validation through its private overlay and retains any failure under
the original transaction identity, so later private reads cannot hide it.

The method returns `false` when cached reads cannot be validated. Callers then
use ordinary data operations. This is the default for other providers and the
native behavior for inherited aliases, whose data has a separate completed
reader authority. A `true` result never recaptures a newer snapshot.
