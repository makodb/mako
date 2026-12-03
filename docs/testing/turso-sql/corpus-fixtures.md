# Typed SQLite fixtures for the Mako corpus

The corpus runner can populate isolated Mako SQL namespaces from ordinary
SQLite fixture files. SQLite reads a private source copy. Turso executes the
reconstruction SQL against Mako, and every test statement then uses that Mako
namespace. The source reader does not execute the test body or provide a
fallback when Mako rejects it.

The loader binds NULL, integer, real, UTF-8 text and blob values. It preserves
accessible hidden rowids, including negative values, and restores explicit
indexes, views, triggers and AUTOINCREMENT counters. It recreates generated
columns through their original definitions. Triggers are installed after data
copying so they do not fire twice. Source `user_version` and `application_id` are
restored. The later [schema-version checkpoint](schema-version.md) also writes
and verifies the source `schema_version`, including zero and negative cookies.
The original checkpoint below required the reconstruction history to produce
the same cookie.

Each source has an immutable main-file and optional WAL fingerprint. The runner
archives those input bytes before opening a separate private load copy. A source
change during copying, import or later cache reuse fails explicitly. The loader
checks source integrity before reconstruction. Importing rows from a corrupt
physical file would erase the condition its test is meant to exercise, so those
fixtures are refused.

After a successful import, the runner captures the template's logical objects
through the public scoped KV interface. It checks namespace bounds, ordered
progress and the final empty scan page. Writable tests receive a fresh namespace.
The later [read-only reuse checkpoint](readonly-fixture-reuse.md) lets immutable
handles share the template with private connection and TEMP state. Copies use
ordinary Mako transactions, and a writable connection is exposed only after
every copy batch succeeds. A failed or
uncertain batch is never replayed. The incomplete namespace and original outcome
identity remain available for diagnosis.

Setup batches do not divide a test's SQL transactions. The SQL test body retains
its normal atomicity and capacity limits. The loader bounds each physical input
at 128 MiB and both individual templates and the total logical template cache at
64 MiB. Row imports use at most 512 bound values and 128 rows per statement,
with a 1 MiB payload target. Logical copies use at most 1,024 objects and 4 MiB
per transaction. Oversized records and objects fail explicitly.

The CI corpus mode generates both default databases from the pinned Turso source
with seed 42 and 10,000 users unless `MAKO_SQL_CORPUS_DEFAULTS` names existing
inputs. It records the generator binary and both input hashes. Native Turso
performs seed generation only. Tests run through `mako_sqltest` over Mako. Fixture
traces record import and preparation durations, source identity, object count and byte
count.

## Range dependency work

The first large fixture runs exposed repeated timestamp scans in the RocksDB
transaction adapter. Runtime pagination requests individual lookahead rows;
each request recalculated the maximum timestamp of the remaining range. This
made template capture quadratic in the number of logical objects.

The transaction now retains one range maximum from its immutable snapshot and
reuses it for contained ranges in the same table. Reusing the larger maximum is
conservative. Wider ranges or a different table require another scan. Storage
health checks and range certification still execute before a cache hit. The
cache includes tombstones and records omitted by a row limit. It does not add a
transaction authority or change durable data formats.

Native component cases check covered and wider ranges, table changes, deleted
keys, concurrent publication, old-snapshot certification failure and fencing on
a cache hit. A 4,096-bound continuation history requires one timestamp walk.
The copied-store diagnostic scans 22,766 objects in 25.64 seconds after this
change. This is a debug diagnostic result, not a release performance claim.

## Qualification

Both RocksDB and Masstree pass two runner tests, strict runner Clippy and the
production dependency check. Each engine passes 158 selected upstream cases and
four generated-default cases, with no failures, framework errors or skips. The
four default cases run a point lookup and a full-table text filter against both
rowid-alias and ordinary integer-primary-key layouts. They reuse each imported
template while giving every case a separate namespace.

The RocksDB production change also passes all 43 transaction-component cases,
strict component Clippy, 111 native SQL cases, six SQLite differential cases,
five replication cases, seven multi-owner cases and 85 shared-KV histories.
The CLI passes one formatter case, 14 process cases with test hooks, 13 process
cases in the production build, strict Clippy and the production dependency check.
Counts include the native suites' child-process entry points.

Both CI runs generate fresh default inputs. The RocksDB corpus directory is
`runs/20261130T140547-avlXqZ`; Masstree uses
`runs/20261130T141925-oN2vCG`. Their 158-case slices finish in 69.08 and 41.75
seconds, respectively. The four default cases, including import and cloning,
take 600.08 and 381.39 seconds. These are debug test durations, not production
query benchmarks. The fixtures retain the same input hashes as the preflight
runs. The manifest also records each running corpus executable's SHA-256.

The expanded runner history checks WAL input, typed values, hidden rowids,
sequences, generated columns, views and triggers. It imports 600 ordinary rows
and fourteen 300,000-byte blobs. Its 757 logical objects occupy 4,291,583 bytes,
crossing the parameter and 4 MiB copy-batch boundaries. The generated default
fixtures contain more than 22,000 objects each and also cross the 1,024-object
copy and scan-request boundaries. Two writable clones diverge independently; a
later read-only clone still sees the original data. Capturing the template again
proves that clone mutations did not change its KV objects. Missing files, changed
inputs, corrupt files and unsupported forms fail explicitly.

The frozen implementation tree is `a1378536742a3e595a02c7800ccc928752c7b295` over
`fb43fccb9c93d0b9ea101e0e0e05c91fbd6c3daf`. Turso remains at the 20-patch tree
`ed08a7d840553fca1b918754a3fe5fd631a14059` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. The final qualification check confirms
that its source hashes stayed unchanged. The
[675-artifact manifest](corpus-fixtures-logs.sha256) records source, commands, logs,
generated inputs, archived fixture bytes and durable-directory hashes under
`/var/tmp/mako-turso-sql-build`.

Two earlier import attempts were cancelled before template publication. Their
fixtures and source snapshots remain recorded. A child launched under GDB and
copied-store probes located the repeated timestamp work. The initial rejected
debugger attach and the raw-store probe that used the managed directory instead
of its native generation subdirectory remain diagnostic failures. They are not
passing tests or evidence of database corruption.

The bundled source reader is SQLite 3.50.2; the separate differential oracle
remains SQLite 3.50.4. Corpus dependencies stay outside production SQL packages.
WITHOUT ROWID, virtual and shadow tables, invalid UTF-8 text, fully shadowed
hidden rowids and physical corruption fixtures remain
open. The full applicable Mako corpus, broader API compatibility and sanitizer
campaign remain incomplete.
