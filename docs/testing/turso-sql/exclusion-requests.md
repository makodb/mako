# Production reader exclusion requests

SQL KV sessions can request reader exclusion before consuming their staged
writer. The request visits every original owner, even after a typed Pending or
Capacity reply. Pending and Capacity preserve the transaction identity, private
rows, savepoints and cursors. Lost or malformed replies poison the original
attempt and require cleanup. They never start a replacement transaction.

The wire format appends action tag 19 and value tag 8. The reply carries only
Granted, Pending or Capacity, without exposing native gate IDs. Each participant
requires its original scoped capture and exact live, final Reserved ownership.
It records a new gate before any fallible post-check or reply. Lock and prepare
retain the previously qualified exclusion rules and durable format.

Completed-reader successors retain their source and its exact per-owner read
lease IDs. Before first exclusion, the participant borrows that completed native
view and confirms its scope and physical completion. The gate captures the
reader capability under the common admission mutex. Retries use the same source
identity and can advance even after the source lease closes. They cannot exempt
a replacement reader or reopen a prepared gate. Promotion and reversal cannot
change a writer that owns exclusion.

The SQL frontend still uses the WAL-compatible policy. This checkpoint supplies
the KV operation needed for rollback-style EXCLUSIVE and pre-commit admission;
it does not enable those SQL policies.

## Qualification

Focused protocol tests cover appended wire tags, malformed identities, all
reply combinations, membership changes, lost replies and final Reserved facts.
The wire tests first failed against the old format. Staged-session tests cover
typed refusals and sticky uncertainty without losing private effects.

Nine focused native request histories pass in the isolated draft. They cover
pending admission, exact completed-source exemption, closed source leases,
changed or incomplete sources, prepare and physical completion, lost requests,
unavailable abort, saved prepare with a lost reply, and delayed successful
replies after participant expiry. The cleanup history checks both Pending and
Granted replies with available and unavailable abort. Resolving the original
identity twice does not replay effects. A late reply cannot release a newer
transaction's gates.

The initial prepare-loss test incorrectly used an unscoped read to test a SQL
namespace gate. The corrected history uses scoped capture and passes. Both logs
and the failed fixtures remain available. Two source-audit assertions initially
used different identifier spellings from the implementation; the corrected
correspondence audit passes without changing protocol decisions.

Three distributed KV histories cover Pending across owners, retained-source
successors, savepoint retention and lost exclusive commit replies. All 39 staged
tests pass. Strict core, runtime and KV Clippy passed during draft development.

The primary qualification base is `7ac6db853`, after merging mainline
`2991e626d82d9723db8754462be891f95d588bc7`. Every transferred existing path matched
the durable-exclusion checkpoint before transfer. The primary run includes the
merged RocksDB wrapper fix in both workspaces. Full source inputs are frozen in
`logs/sql-exclusion-request-source-01.json` under `/var/tmp/mako-turso-sql-build`.
All 111 native runtime/claim histories, 24 recovery histories, 69 public KV
histories and 32 Rocks API histories pass. Strict core, runtime and KV Clippy
pass. The full upper gate passed 114 stages in 241.496 seconds under the unchanged
300-second limit. It ran 271 protocol scenarios, 59 workspace tests and 30
sharding tests. All 90 STO decisions verified, and the required semantic negative
controls were rejected. Its report is
`mako-upper/upper/runs/20261129T223856-8s1juxg_/report.json`, relative to
`/var/tmp/mako-turso-sql-build`.

SQL qualification passes 49 native SQL histories, six SQLite differential cases,
69 SQL-linked KV histories, the pinned C oracles and strict Clippy. CLI
qualification passes one output-failure unit test, ten hook-enabled process
cases, nine production process cases, strict Clippy and the production dependency
check. SQL ran in `runs/20261129T225925-4UZCvs`; CLI ran in
`runs/20261129T231041-CkJ7Kq`.

All 5373 frozen inputs and 351 upper inputs matched after qualification. The
176 logs, reports and source/fixture manifests are hashed in
[exclusion-requests-logs.sha256](exclusion-requests-logs.sha256). No Turso patch
changes are included. The fourteen-patch tree remains
`0020574cd0c9960060d56aa413ff7245ea98eca4`. The final mainline fetch still reports
`2991e626d82d9723db8754462be891f95d588bc7`, already merged.

Next, connect exclusion to SQL pre-commit admission and rollback-policy
lifetimes. Explicit COMMIT must retain its private transaction on BUSY;
autocommit writes must roll back when the busy handler declines a retry.
