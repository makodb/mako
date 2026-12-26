# SQLite compatibility qualification

The target oracle is SQLite 3.50.4. Its source archive and published source
hash are pinned in `dependencies/sqlite-oracle/pin.toml`. Build it with
`bash ci/sql.sh oracle` inside the container. The source hash comes from
the [SQLite release record](https://www.sqlite.org/releaselog/3_50_4.html).

Turso's pinned `COMPAT.md` also targets 3.50.4. Its locked `rusqlite` 0.37.0
dependency bundles SQLite 3.50.2 through `libsqlite3-sys` 0.35.0. Upstream
Rust tests remain useful regression checks, but they do not replace our
versioned 3.50.4 oracle.

The [public SQLite Tcl survey](sqlite-tcl.md) compares the original
3.50.4 files with a standalone SQLite control and Mako's KV model.
The [per-file table](sqlite-tcl.tsv) separates SQL differences from
control gaps and interrupted runs.

Initial native histories now exercise ordinary tables, indexes, SQL mutations,
savepoints, retained readers, schema rollback and engine reopen over Mako. See
[the adapter checkpoint](native-sql.md) and [ownership/reopen evidence](sql-ownership.md).
These establish partial coverage, not full qualification of any SQL feature.
Upstream support claims remain inputs to the inventory. Every row needs its
complete reproducer or corpus, outcome and source identity before closure.

| Area | Initial upstream finding | Mako qualification required |
| --- | --- | --- |
| Ordinary tables, indexes, CRUD, joins and aggregates | Available upstream | Model, single-shard, distributed, restart, and SQLite differential checks |
| DDL and catalog | Available upstream | Transactional schema visibility, rollback, concurrent prepare, restart |
| Transactions and savepoints | Available with documented statement lifecycle differences | Read consistency before results, statement rollback, nested savepoints, outcome resolution |
| WITHOUT ROWID | Experimental, effectively insert-only | Updates, deletes, UPSERT, secondary indexes, uniqueness, foreign keys and composite keys |
| Window functions | Missing functions and custom frames | Full function and frame corpus |
| Generated columns | Virtual only, partial affinity | Stored columns, affinity, indexes and schema changes |
| View triggers | INSTEAD OF triggers unsupported | Trigger compilation, writes and rollback |
| Text representation | Invalid UTF-8 bytes change when converted to text | Byte-preserving SQLite text behavior across expressions, storage and bindings |
| Collations | Custom collations missing; unknown names can use default silently | Comparison identity, unknown-name errors, registration and distributed index ordering |
| Same-connection active writes | Some interleavings return busy or reset differently | SQLite statement lifecycle and commit/reset/error behavior |
| C API | Numerous missing calls and stubs | Versioned symbol inventory and behavior tests, including UTF-16 and callbacks |
| Backup and BLOB API | Missing C entry points; internal functionality differs | Incremental BLOB lifetime, transactional backup/import/export |
| ATTACH, TEMP and pragmas | Native pager semantics | Distributed atomicity scope, temporary rollback, explicit storage mappings |
| FTS and extensions | Tantivy FTS differs from SQLite FTS3/4/5 | SQLite extension compatibility and lifecycle |
| Recovery and durability | Turso WAL/MVCC controls native storage | Mako-owned durable decisions, failover, migration, crash and cancellation histories |

The [compatibility inventory](compatibility.tsv) preserves every row from
the pinned Turso `COMPAT.md`. The Mako status is `unqualified` where native
coverage has yet to start, `partial` where linked histories cover some
behavior, and `unsupported` for explicitly excluded interfaces.

The [C API inventory](c-api-symbols.md) records declarations and exports.
Its [nine unsupported application functions](c-api-symbols.md#unsupported-application-functions)
include `sqlite3_transfer_bindings`, which has no upstream table row.
The upstream table lists `sqlite3_wal_hook` twice. Exported functions still
require behavioral qualification. No row is marked fully qualified. In particular, the transaction rows still need
defensive connection configuration and broader distributed recovery
qualification. Initial
[concurrent schema and uniqueness histories](schema-races.md) now pass; these
cover selected interleavings and do not close the DDL/index corpus.
[Sequential SQLite comparisons](sql-differential.md) now cover conflict policies,
foreign keys, trigger rollback, AUTOINCREMENT and record-limit rejection. They
compare typed rows, primary error codes and autocommit state after each statement.
[Schema rollback histories](schema-rollback.md) cover persistent cursor invalidation
and continued local-sort results. [Unfinished-writer rollback](writer-rollback.md)
now covers buffered RETURNING, obsolete statement cleanup and model I/O waits.
[Interrupt histories](interrupt.md) cover short statements, progress handlers,
whole writer rollback, reader preservation, reset/finalize and pending I/O.
[Completed-reader write upgrades](successor-writers.md) now cover successor
identities, retained SQL cursors, stale admission, savepoint rebinding and lost
successor outcomes.
[IMMEDIATE histories](immediate.md) now cover namespace reservations, fresh
retry, existing-reader staleness, nesting precedence, live writer promotion,
savepoint retention and uncertain completion. The [WAL policy](wal-policy.md)
adds EXCLUSIVE under that explicit policy, journal reporting and native-control
refusal. [Native scoped readers](scoped-readers.md) add admission ownership
through participant capture and exported-view lifetimes, with native scope
checks and exact-ID cleanup. [Durable exclusion](durable-exclusion.md) adds journal
and recovery ownership, with native, SQL and CLI qualification.
[Production exclusion requests](exclusion-requests.md) now bind original
participants and completed source leases, with protocol, native, recovery,
public KV, Rocks, SQL and CLI qualification.
[Logical commit admission](precommit.md) now preserves explicit transactions on
BUSY, cleans up automatic writes after declined retries and resumes original
commit I/O. The [fixed rollback policy](rollback-policy.md) now persists database
selection and binds EXCLUSIVE and commit admission to native exclusion. Its
61 native SQL histories, six SQLite comparisons, 69 linked KV histories and
CLI qualification pass. [Rollback variants](rollback-variants.md) add local
PERSIST/TRUNCATE settings and ignored requests after storage modification.
Qualification passes 23 storage tests, 66 SQL histories, six SQLite comparisons,
69 linked KV histories and the CLI suites. [MEMORY policy](memory-policy.md) now
adds the connection-local setting with statement/schema/savepoint rollback and
commit exclusion. Both engines pass 68 SQL histories, six SQLite comparisons
and the CLI suites. The [journal-query checkpoint](journal-query.md) matches
cursor lifetime, deferred writes, statement failure, schema reprepare and BUSY
cleanup. It passes 77 native SQL histories, six SQLite comparisons and the CLI
suites on both engines, plus 68 frontend model cases. The
[runtime journal transition checkpoint](journal-transitions.md) adds WAL/rollback
switching with separate cached mode, durable policy and original connection
membership. It passes 92 SQL histories and six differential cases per engine,
both CLI suites, 71 frontend model cases and 96 SQLite reference histories.
The [journal-options checkpoint](journal-options.md) adds OFF, prefixes,
empty-string selection and numeric arguments. It passes 100 SQL histories and
six differential cases per engine, both CLI suites, 72 frontend model cases
and 215 SQLite reference histories. OFF retains Mako's atomicity and durability.
The [SQL replica checkpoint](replication.md) covers leader loss, joined private
header/row/schema changes, lost commit replies and an isolated idle WAL
connection on both engines. It uses three replicas of one logical owner.
The [multi-owner checkpoint](distributed.md) adds row/index/catalog commits,
split-index scans, migration drainage and lost replies across two data owners.
The [constraint-code checkpoint](constraint-codes.md) fixes its exposed UNIQUE
code gap. Seven constraint classes retain their extended codes and messages in
the Rust API and CLI. Other error classes, the C reset/finalize contract,
defensive configuration and broader recovery remain open. The
[prepared recovery checkpoint](prepared-recovery.md) adds a coordinator crash
during partial commit installation and fixes stale admission routing on cold
restart after migration. Other crash schedules and interrupted SQL migration
remain open.
The [Masstree retained-view checkpoint](masstree-read-view.md) passes the same
66 SQL histories and six differential cases, but its broader KV run exposes a
distinct-key absence conflict and its writer diagnostic shows substantial
contention. The [HLC merge](hlc-mainline.md) is qualified, and the subsequent
[point-validation checkpoint](masstree-point-validation.md) fixes that absence
conflict and maximum-key scan boundaries. Its 70-case shared KV inventory and
Masstree CLI checks pass. The [writer-counter checkpoint](masstree-writer-lanes.md)
removes the ordinary-write metadata mutex and improves measured eight-writer
throughput. Its full Masstree SQL/KV/CLI runs and 110 focused ASan cases pass.
TSan startup is blocked by the container address layout. Broader two-engine
recovery and sanitizer qualification remain open.
[Row-column bounds](row-bounds.md) now reject invalid indices in the exposed
Rust getters before accessing register memory. Focused native checks pass on
both engines, alongside the full core and logical model suites.
Distributed cancellation and broader application API behavior remain open.
The inventory retains upstream descriptions by the Turso authors under their
[MIT license](../../../dependencies/turso/LICENSE.md).

Run the native Turso SQL regression corpus with `bash ci/sql.sh conformance`.
This command uses Turso storage. The [Mako corpus runner](corpus-runner.md)
now passes 158 selected upstream cases and four generated-default cases on each
engine after the [typed-fixture checkpoint](corpus-fixtures.md). The loader
preserves typed values, accessible rowids, indexes, views, triggers and sequence
counters, and isolates each test in a fresh Mako namespace. Fixed read-only access
and its selected lifecycle histories also pass. Use `ci/sql.sh mako-corpus` for
the Mako backend. The [schema-version checkpoint](schema-version.md) adds
transactional cookie assignments, signed wraparound and fixture imports with
arbitrary cookies. Both engines pass 117 native cases, seven differential cases,
the recovery and CLI suites, and the same 158-case corpus slice. The
[query-only checkpoint](query-only.md) matches prepare/step ordering, write
refusal and boolean literals. Both engines pass 121 native cases, eight
differential cases, CLI checks and an expanded 196-case slice. The
[integrity checkpoint](integrity.md) adds logical object verification before
SQL semantic checks. Both engines pass 124 native cases, nine differential
cases, replica/distributed recovery and an expanded 283-case slice. Structural
verification has a bounded reference budget; full coverage remains open. The
[larger-statement checkpoint](large-statements.md) addresses the next observed
4,000-row aggregate failure and repeated base-scan work. Both engines pass 126
native SQL cases, nine differential cases, recovery/CLI checks, 86 shared-KV
histories and 88 focused corpus cases. These do not establish complete SQL or
capacity compatibility. The
[WITHOUT ROWID primary-tree checkpoint](without-rowid-primary-trees.md) adds
logical primary trees and fixes affinity order and key collation overrides.
Both engines pass two focused native histories, one SQLite differential history
and 125 corpus cases. The 90-case logical model and full native Turso regression
suites also pass. The [DELETE checkpoint](without-rowid-delete.md) adds
composite-key target retention, trigger re-seeks and correct hidden rowid alias
binding. Its 93 model tests and full core/native Turso suites pass. Both Mako
engines pass 130 native histories, 12 differential histories, replica/distributed
recovery, 86 shared-KV histories and 374 selected SQL cases. The
[UPDATE checkpoint](without-rowid-update.md) adds retained primary keys and
UPDATE FROM values, trigger re-seeks and corrected RETURNING values. It passes
95 logical models, 1,874 core tests and 23,431 native Turso SQL cases. Both Mako
engines pass 133 native histories, 15 differential histories, replica/distributed
recovery, 86 shared-KV histories and 700 selected SQL cases. Its selection defers
four ATTACH cases and excludes five existing CLI-only RETURNING cases.
The [combined WITHOUT ROWID checkpoint](without-rowid-dml.md) adds
complete primary-key locators, UNIQUE constraints, schema changes and both
conflict operations and foreign keys. Its final frontend passes 116 models, 1,874 core tests and
23,654 native SQL cases. Both Mako engines pass 147 native histories,
25 differential histories, replica/distributed recovery, 86 shared-KV histories
and 1,955 selected SQL cases. The selection retains its TEMP/ATTACH, CLI and
extension exclusions. The [trigger/view checkpoint](triggers-and-views.md)
implements recursive execution, rowid UPDATE order and INSTEAD OF view writes.
Its frontend suites pass, but Mako qualification is incomplete: the RocksDB
SQLite differential gate exposes a stored-schema-text mismatch after native,
replica and distributed histories pass. Preserve the SQLite expectation and
fix the text before completing both engines' remaining checks.
The [TEMP and schema-text checkpoint](temp-and-schema-text.md) now passes its
frontend qualification and is running combined Mako checks. It adds private
TEMP lifecycle and metadata, SQLite CREATE text preservation and catalog-based
TEMP trigger ownership. Full backend compatibility remains incomplete.
Both root41 adapter gates pass all native, replication, distributed, differential
and shared-KV histories, plus strict Clippy. The next combined candidate adds
qualified page-size and semantic-rename frontends. Focused Mako storage,
transaction, recovery, fixture and SQL regressions pass. Its full two-engine
run first stopped on connection opening during reader exclusion. The scoped
metadata-read correction passes focused native and KV histories. Its replacement
run passed RocksDB native and replication histories, then exposed an unwrapped
uncertain connection-opening result in a distributed test helper. Original-ID
opening recovery now passes on both engines. Frontend patches 44 through 46 are
also applied, covering cached page-size preparation, declared catalog names and
TEMP page-size hints. The current 271-input candidate requires 179 native and
2,771 selected SQL cases per engine. Every previously selected case remains.
Both engines pass the 12 affected native histories, two opening-recovery
histories and 40 new SQL controls. The complete combined gate is running.
Unsupported fixture forms, persistent ATTACH, read-only WAL journal error
mapping, defensive configuration and the full applicable corpus remain open.
TEMP support is implemented, with its broader combined qualification pending.
Snapshot-only tests are excluded by the upstream testing guide's
`--snapshot-filter __never__` selection and must be recorded as exclusions.
Keep upstream failures separate from new backend failures. Passing this corpus
alone does not establish full SQLite compatibility.

The later [catalog/attachment checkpoint](catalog-aliases.md) implements
persistent and private attachments, lazy selected-catalog reads, shared
transaction ownership and failure fencing. Private page controls and main
admission for change capture pass 127 focused histories per engine. The
[capacity checkpoint](capacity.md) adds logical allocation counts and local page
limits, with 24 affected native histories per engine and 202 pinned SQLite
steps. These supersede the earlier unsupported-ATTACH/page-control findings.
The five-case attachment corpus failure and the earlier combined maintenance
failure are retained; complete regression on the integrated source is pending.
