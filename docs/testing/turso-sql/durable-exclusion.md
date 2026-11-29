# Durable reader exclusion

A prepared SQL writer can now persist granted reader exclusion with its redo.
`PrepareExclusive` appends journal record tag 5 and requires a Reserved writer.
The participant checkpoint encoding appends tag 3. Existing record tags 0 through
4 and participant tags 0 through 2 keep their bytes. Independent copies of the
previous writer format decode the old records and reject the new ones. Human
readable entries default a missing exclusion flag to false and reject invalid
ownership combinations.

The native participant owns its reader gate alongside its writer claim. Recovery
restores both under the common admission mutex before foreground admission can
open. A partial restore permanently closes admission. Repeated recovery preserves
the same frozen ownership. Saving a completion record alone does not release
either claim; the original participant must confirm physical install or abort.
Cleanup failure fences admission, while exact physical cleanup remains possible.

Lock and prepare reject pending exclusion. Prepare freezes a granted gate with
its writer before journaling. Initial writer cancellation cannot remove a reader
gate, and repeated writer acquisition preserves the participant's existing gate.
Production exclusion requests are the next checkpoint. SQL still uses the
qualified WAL-compatible policy; rollback-journal SQL modes remain disabled.

## Qualification

The first native restart history failed because a new scoped reader was admitted
while durable exclusion was unresolved. The fixed abort and commit histories
both pass. They keep readers blocked after a saved completion and admit them only
after the original native participant confirms completion.

Four additional binding histories cover pending exclusion, idempotent prepare
and authority reentry, recovery capacity failure, invalid writer mode, and wrong
completion identity. The shared storage history covers empty and nonempty redo,
Commit and Abort, reopen, checkpoint transfer, and duplicate completion. The log
contract exercises the same exclusion records through memory, local and Raft
adapters. All 102 native runtime/claim histories and 24 recovery histories pass.
Strict runtime Clippy and the 17 journal format tests pass.

Two test-fixture corrections are recorded. The capacity test first requested an
invalid zero-slot registry; it now fills a valid one-slot registry before the
second restore. The direct binding tests also explicitly wait for initial
service recovery before acquiring claims. Their failed logs and fixtures remain
available. A standalone source-audit invocation initially omitted the verifier
environment. The corrected audit uses the checksum-pinned verifier archive.

The full upper gate passed 112 stages in 293.963 seconds under the unchanged
300-second limit. It ran 264 protocol scenarios, 57 workspace tests and 30
sharding tests. All 90 STO decisions verified with zero errors, and all required
semantic negative controls were rejected. The report is
`mako-upper/upper/runs/20261129T215847-ftlwo9t2/report.json`, relative to
`/var/tmp/mako-turso-sql-build`.

All 66 public KV histories and 32 Rocks API histories pass, along with strict KV
Clippy. SQL qualification passes 49 native SQL histories, six SQLite differential
cases, 66 SQL-linked KV histories and strict Clippy. CLI qualification passes one
output-failure unit test, ten hook-enabled process cases, nine production process
cases, strict Clippy and the production dependency check.

All 5283 frozen inputs and 348 upper inputs matched after qualification. SQL ran
in `runs/20261129T221252-S8PzNv`; CLI ran in `runs/20261129T222223-0vqNm0`.
The 166 logs, reports and source/fixture manifests are hashed in
[durable-exclusion-logs.sha256](durable-exclusion-logs.sha256).
No Turso patch changes are included. The previously qualified fourteen-patch
Turso tree remains `0020574cd0c9960060d56aa413ff7245ea98eca4`.

The qualification base is `fa51b76c3971cf86dbc0c7b9651fa24f5c7296ca`, which merged
`origin/mako-dev` at `543eab69a64181a38536b4af6be2628ca0026d66`. That mainline change
releases migration metadata workers during shutdown and strengthens migration
reopen checks. Its two ordinary migration cases and maximum-value migration case
passed. An initial invocation requested the third case under an incorrect name;
the corrected case ran separately, and both logs are retained.

Next, bind exclusion requests to the original participants and exact completed
read leases. Then add SQL pre-commit admission that retains explicit transactions
on BUSY and matches SQLite's autocommit rollback behavior.
