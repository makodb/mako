# WITHOUT ROWID primary trees

The empty-database corpus continuation passed 191 cases and then reached
`alter-add-column-keeps-without-rowid-primary-key-on-conflict-ignore`. Turso's
logical connection had disabled WITHOUT ROWID. Enabling the parser flag also
required a logical cursor descriptor and integrity metadata for primary trees.

A WITHOUT ROWID primary tree stores complete row records, ordered only by their
primary-key fields. Turso now describes that tree with its key comparison rules
and declared column count. Mako uses its existing logical index-tree storage.
It continues to own transactions, views, savepoints, commit and recovery.
Integrity validation accepts records with all primary-key fields and no more
than the declared columns. This allows older rows to omit columns added later.

Two tests exposed problems in Turso's shared record handling:

- INSERT applied affinities in declaration order even though its registers
  followed primary-key storage order. An INTEGER key became TEXT when declared
  after a TEXT payload. MakeRecord now receives affinities in register order.
- Primary-key cursors used the column's collation and ignored COLLATE on the
  primary-key constraint. A NOCASE key over a BINARY column admitted both `a`
  and `A`. Key metadata now uses the constraint's collation when present.
  Ordinary column comparisons retain their declared collation.

Both the page-backed and logical cursor paths share primary-key metadata.
The fixes retain the original SQL text and apply above persistent storage.
They do not add a pager or VFS path for Mako rows.

## Evidence

The new model history first failed at the feature gate. After cursor routing,
it failed on INTEGER values returned as TEXT. Once that was fixed, the test
needed a correction to its constraint assertions: Turso's default SQLite
formatter reports base code 19. The model now checks that code and the specific
message. Mako's native tests still require extended codes 1555 and 1299.
The separate collation test first returned three rows where SQLite permits two.

The native histories check private schema, retained-reader visibility, default
columns after rollback, key constraints and integrity checks. A second history
inserts 70 primary keys of 10,005 bytes, exercises logical tree splits, scans in
both directions and reopens a SQL connection. The differential history compares
typed results, constraints, change counters, savepoints, schema changes and
collation overrides with pinned SQLite 3.50.4.

Four upstream SQL regressions cover affinities and explicit primary-key
collation. The original failing ALTER TABLE file remains unchanged. The default
Mako corpus command now also selects the repository's owned SQL regression
directory.

The logical model passes 90 tests. Turso's core passes 1,874 tests with nine
existing ignores. Its native SQL corpus passes 23,404 cases with 873 skips.
Both Mako storage engines pass the two focused native histories, the SQLite
differential history, two corpus-runner tests and 125 selected SQL cases.
Strict Clippy and production dependency audits pass on each engine.

The selected Mako corpus includes the unchanged ALTER TABLE failure, the four
new regressions, the upstream WITHOUT ROWID file, affinity and integrity cases,
and owned trigger regressions. This checkpoint uses focused Mako histories;
it does not rerun the earlier complete SQL lifecycle, replica, distributed,
shared-KV or CLI suites. The shared KV, runtime and storage-engine sources are unchanged.
The full upstream corpus above runs on Turso's native storage, not Mako.

The [618-artifact manifest](without-rowid-primary-trees-logs.sha256) records
passing and failing runs, command inputs and retained database hashes. Source
hashes remained unchanged through qualification. The Mako base is
`222bd90f034cd3659f9c0fa1915020aa99defcdb` and the 24-patch Turso tree is
`dc5b349026a1a8dc7ec14204893cd19636222250`. Artifacts are retained under
`/var/tmp/mako-turso-sql-build`. Mainline `origin/mako-dev` was fetched and
merged again; it was already an ancestor of this branch.

## Remaining work

This checkpoint does not establish complete WITHOUT ROWID compatibility.
Turso still rejects UPDATE, DELETE, secondary indexes and UNIQUE constraints,
UPSERT/REPLACE, foreign-key writes and some REINDEX/ALTER operations. Its existing
WITHOUT ROWID corpus contains rejection tests for those operations; passing
those tests confirms the guards, not implementation of the missing SQL.

Fixture import still requires a rowid. Full Mako corpus coverage, TEMP/ATTACH,
physical SQLite file APIs, the C API and remaining recovery/sanitizer/performance
qualification remain open. No compatibility requirement is waived here.
