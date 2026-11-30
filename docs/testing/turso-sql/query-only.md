# Query-only preparation and execution

Logical SQL now accepts write statements during preparation when `query_only`
is enabled. Their first write transaction instruction returns `SQLITE_READONLY`
at execution. The check includes IMMEDIATE and EXCLUSIVE before the fixed
read-only reservation downgrade. DEFERRED remains allowed.

A refused statement preserves prior private writes and savepoints. An active
RETURNING writer continues after the flag changes. Transaction admission also
survives a pending backend begin; resuming accepted I/O does not apply the new
flag to that earlier operation. A later write statement sees the current flag.

SQLite changes this PRAGMA flag during preparation, then expires prepared
statements when the setter executes. The logical frontend now follows that
ordering. An older prepared query of the flag keeps its compiled result until
the setter executes. A setter prepared earlier does not reapply its value merely
because another setter was prepared afterward. Reset after expiration reparses
the statement and applies its prepare-time effect again.

Boolean token conversion also matches SQLite. ON, YES and TRUE enable the flag
without regard to case. Tokens starting with a digit use the leading 32-bit
integer truncated to one byte. Consequently 257 and 1.5 enable it; 256, 0.5 and
out-of-range integers disable it. Unquoted +1 enables it, while -1 and quoted
'+1' disable it. Hexadecimal prefixes and quoted trailing text follow the same
rules. Invalid unquoted numeric underscores remain syntax errors.

## Regression evidence

Five model histories failed against the old frontend. A sixth pending-begin
history finished its original write but then failed while preparing the expected
blocked successor. Seventeen of 38 SQL literal cases failed before the conversion
fix. These failures remain preserved. The first implementation build failed
because it inspected an Arc after moving it into PRAGMA translation. No tests
ran in that attempt; the corrected build passes all 85 logical model tests.

The SQLite 3.50.4 probes cover 38 literals, 24 reserved-BEGIN histories across
journal policies and fixed read-only access, 12 write classes, active RETURNING,
existing private writes and savepoints, and prepare/step ordering. The native
Mako cases repeat preparation, execution, private-state and reservation behavior
under both WAL and rollback concurrency policies. A new differential case
compares typed results, primary error codes and autocommit state.

A separate SQLite reference probe confirms that `query_only` still permits
journal-mode transitions. Its write restriction is not a ban on every change
to a database file. Logical journal transitions use the provider's separate
callback; do not add a blanket query-only rejection to that callback.

## Qualification

Both RocksDB and Masstree pass 121 native SQL cases, eight SQLite differential
cases, one CLI formatter test, 14 CLI process tests with hooks and 13 production
CLI process tests. Each engine also passes two corpus-runner tests and 196
selected upstream SQL cases. Strict Clippy, production dependency checks,
source preparation and component accounting pass. The logical model passes
85 tests; the core passes 1,874 with nine ignored. Source hashes match after all
gates. The separate production CLI probe on both engines confirms journal-mode
transitions under query_only, INSERT refusal with code 8 and durable reopen.

The [590-artifact manifest](query-only-logs.sha256) records the evidence.
Observed corpus executable hashes are `4dff766d62b9be838355684703e41888dea9ee5d2705882816b2ad62fe6b9c05` for RocksDB and
`9bd1afc1a7228f102293d1ecaa79ca95f7b60b1ea4483f6c36f87e37e85c3ca3` for Masstree.

The frozen Mako implementation tree is
`211396568d2030ebf76420ca33f3d61307eca855` over
`259e6ae7f9ec23a1d4edd08b944939500bef5415`.
The 22-patch Turso tree is `85f306c67204acb2a52deb8bde78f480fadeb74e`
over upstream `a574b02af3fd637a620b62525c6b62250c887654`.
The manifest preserves source, commands, SQLite probes, failing regressions,
qualified executable identities and retained corpus artifacts under
`/var/tmp/mako-turso-sql-build`.

The execution and expiration changes apply to logical storage. Native Turso
retains its existing prepare-time write checks; the boolean conversion is shared.
VACUUM, TEMP/ATTACH, C API reset/finalize, defensive configuration, physical-file
operations and the full applicable Mako corpus remain open.

No Mako KV or physical engine production code changed. The prior checkpoint's
replica and multi-owner recovery runs, generated-default fixture queries and
the broader KV, upper and sanitizer gates are not repeated here. This checkpoint
does not establish full SQLite compatibility. Next, run the full Mako corpus
with retained failure evidence and address the first actual failing case.
