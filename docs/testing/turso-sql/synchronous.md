# SQLite synchronous controls

Status: isolated frontend correction; broad standalone qualification passes.
Native Mako qualification and integration remain required.

The Mako corpus reports failures for ordinary `PRAGMA synchronous` reads,
attachment settings and table-valued queries. The frontend rejects these
operations whenever the main database uses logical storage. Native Turso also
reports `EXTRA` as 2 instead of SQLite's 3 and handles several aliases and numeric
tokens differently.

The first five regression tests reproduce four logical-storage rejections and
the native `EXTRA` mismatch. Their original executable and source remain in
`sql-synchronous-before-01.json`. The first correction passes all five cases
and all 218 selected logical models, including the native control. The model
checks that a setting belongs to one connection, does not modify stored data,
and returns to its default after reopen.

The connection stores SQLite's safety level separately from its native I/O
enum. SQL reads preserve SQLite's masked level, including `EXTRA` and its
accepted numeric values. Native I/O maps OFF to OFF, NORMAL to NORMAL, and
higher levels to the existing FULL policy. Mako continues to enforce its runtime
durability configuration. This change does not introduce a new commit authority
or a frontend log. Each attached database retains its own setting; TEMP remains
OFF. All schema setters reject explicit transactions, including an empty BEGIN.

The pinned SQLite 3.50.4 release and debug libraries agree on 196 C observations
covering 40 tokens, schema selection, table-valued reads, transaction rejection
and connection lifetime. `sql-synchronous-oracle-01.json` records those results.

A second probe finds an independent prepared-statement mismatch. SQLite's first
execution of a prepared getter returns the value captured at preparation.
Reusing that getter after reset recompiles it. Turso's global preparation
generation instead makes the first execution read the new setting and increments
its reprepare counter early. Both SQLite references agree on all 12 observations;
the preserved pre-fix Turso library disagrees on the two getter observations.
The original comparison remains false in
`sql-synchronous-prepared-oracle-01.json`.

Two more regressions reproduce that timing error on logical and native storage.
The correction leaves unrelated prepared programs valid after a SQL assignment;
the getter's own Expire instruction still requests reprepare on reuse. All seven
focused cases then pass. They also check a suspended reader and setters that are
prepared but never stepped, including EXPLAIN.

The final candidate adds four SQL cases and the unchanged C fixture with all
five modes, totaling 208 observations per implementation. The final candidate
matches both SQLite libraries on every observation. It passes 1,882 core tests,
18 binding tests, 727 integration cases including 220 logical models, all 60
checkpoint modes, 610 projection observations, seven allocation-failure cases,
PostgreSQL compilation and all 24,489 selected SQL cases. The existing 873 SQL
skips remain. Core lint has the same 104 baseline findings, with none added or
removed; strict binding lint passes. Source hashes match before and after the
run. `sql-synchronous-standalone-01.json` records all 36 checks.

`sql-synchronous-stage-01.json` exports the 90-file candidate at tree
`c541a2b411f03dfa6946a0368e3029d71684fb95`. Its patch passes a read-only apply
check against the managed frontend. It is not integrated.

A fresh Mako provider registers the five C modes and adds six native tests:
restart under both journal policies, plus unresolved commits at OFF, NORMAL,
FULL and EXTRA. The reserved-transaction regression now checks successful reads
and the SQLite error for assignments. Production provider code is unchanged.
Thirteen cases per engine are queued after the corrected-cache native campaign,
using the existing 180-second case limit and one native worker. An initial runner
launch occurred before the preparation record existed; it stopped before any
build or SQL. That orchestration failure is retained separately. The replacement
queue uses the completed, frozen preparation.

The draft is `/build/turso-sql-synchronous-draft`. Its preparation derives from
the 88-file logical rollback-cache candidate, so that earlier candidate's native
gates also remain required. The [evidence manifest](synchronous-logs.sha256)
records terminal results under `/build/logs` and their immutable hashes. Live
native results are excluded until they finish.
