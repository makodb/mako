# Larger SQL statements and bounded scans

A 4,000-row upstream aggregate test reached the generic staged transaction's
4,096-key limit after using about 1.1 MiB. A SQL row owns more than one logical
object, so that limit rejected ordinary statements before the existing byte
budget became relevant. SQL now allows 65,536 staged objects. Both normal
transaction capture and capture during a journal transition use the same limits.
The generic KV default, 32 MiB private-state budget, 65,536 undo-entry budget,
1,024 savepoint budget and native encoded prepare limits remain unchanged.
Budget errors report the attempted and allowed counts and bytes.

The larger histories exposed two sources of scan overhead. Rocks transactions
walked all STO observations to find private writes even when the transaction
had never written. They now skip that walk in that state. A regression records
69,700 visits before the fix and zero afterward, then checks scans after the
same transaction starts writing. Existing range predicates still participate
in commit certification.

The staging layer also fetched one base row at a time while the native server
produced a full bounded page for each request. It now consumes a base page
within one scan call. Pages do not survive the call, and a short nonempty page
never means EOF. The merge still handles private overwrites, inserts and deletes
in both directions. Providers without a bounded page operation return one row.
The captured-page method requires a captured view and uses the native bounded
page path, keeping its routing, authority and page checks. Legacy historical
scan_page calls retain their existing default page size.

## Regression evidence

The unchanged upstream `aggregate-order-reset-after-spilled-group` test passes
after raising the object allowance. Its earlier failure, exact SQL trace and
source/binary identities remain recorded. Two new native SQL histories first
failed at object 4,097 with the original limit. They exercise savepoint rollback,
retained-reader visibility, late uniqueness failure, index creation and writes
during a suspended journal-mode transition.

The scan-page model first needed 82 base calls for a range that fits in twelve
short pages plus EOF. It now uses 13 in both directions. Native coverage checks
that a concurrent write cannot change the captured view. Three 12 MiB values
exercise page continuation, collection-budget rejection and successful reads
in the same transaction after that rejection.

The indexed 5,000-row history originally timed out at 600 seconds. Skipping
empty intent walks alone still exceeded a 300-second run. Consuming bounded
base pages completed the full history, including integrity_check, in 254.09
seconds in the debug build. These are diagnostic runs, not a release benchmark.
The native SQL gate now allows 600 seconds per case for the larger histories.
An initial qualification run exposed a slowdown in the Rocks facade's model
when the shared historical-page default changed to one row. That run was
interrupted after the 10,000-row model exceeded 98 seconds. The final interface
uses a separate captured-page method and restores the historical-page default.

The earlier full-corpus continuation was interrupted after 118 traces to
prioritize files with empty initial databases. It is not a full-suite result.
The first empty-database probe passed 80 cases and then reached unsupported
physical page-size controls. The next passed 248 and then hit the staged-object
limit. These are discovery runs, not compatibility waivers.

Five logical trigger histories derived from the page-spill regression run
without its physical page/cache settings. They retain its trigger, write and
query SQL and add integrity checks. Their permanent source is
`sql/mako-sql-corpus/sqltests/logical-triggers.sqltest`. The original upstream
file remains unchanged and its physical settings remain an open requirement.

## Qualification

Both RocksDB and Masstree pass 126 native SQL histories, nine SQLite differential
histories, five replica histories, seven distributed histories and 86 shared-KV
histories. Each engine also passes the CLI formatter test, 14 CLI process cases
with hooks, 13 production CLI cases, two corpus-runner tests and 88 selected
SQL cases. The selected corpus includes the unchanged 4,000-row aggregate,
logical trigger histories, affinity tests and logical integrity transactions.
Strict Clippy and production dependency checks pass.

The shared KV model passes 45 tests and the Rocks facade model passes 18.
The Rocks transaction component passes 45 tests and strict Clippy. The facade
also passes 34 native cases. The previous integrity checkpoint's
36 storage tests, 88 logical models and 1,874 core tests cover unchanged storage
and Turso code; this checkpoint does not rerun those suites.

The [934-artifact manifest](large-statements-logs.sha256) records successful,
failed and interrupted runs. The first scan regression command selected no tests;
the corrected command exposed 69,700 visits. The first model regression assertion
held a mutex during failure and caused a cleanup panic; releasing that guard
before asserting preserved the same 82-versus-13 failure. An attempted stack
capture failed because ptrace was unavailable. None of those attempts counts as
a successful test or profile.

After qualification, component accounting was corrected to include owned
`.sqltest` files. The new trigger file contributes 115 test lines; all three
inventory tests and the final census check pass. The correction changes only
the inventory generator, its tests and accounting documentation. Compiled Rust,
CI and SQL-test source hashes still match the qualified inputs.

The frozen implementation tree is `0492e8a299fca4d7fd9c346ca738267f1e74c223` over
`7a4e30753e334f0a64fc21b3c3adca6677b2027f`. Turso remains at the 23-patch tree
`b971943b0c981414f14b37bf526974f4d39e5388`. Corpus executable hashes are
`5da925bd5fadf9cedb006c2e280c994048ad0bad75a663a27bb8229973d2c408` for RocksDB and
`9009f12e66693509351244d55c35c59e64e56f2573453e0c0126d4c4cb756ed0` for Masstree.
Artifacts and retained database hashes are under `/var/tmp/mako-turso-sql-build`.
Mainline `origin/mako-dev` was fetched and merged at the recorded checkpoint;
it was already an ancestor of this branch.

Full Mako corpus coverage, physical SQLite controls and file APIs, TEMP/ATTACH,
WITHOUT ROWID, C API behavior and broader recovery/sanitizer/performance checks
remain open. A typed SQLite mapping for staged resource exhaustion also needs
qualification. Completed readers currently use the safe one-row page fallback.
