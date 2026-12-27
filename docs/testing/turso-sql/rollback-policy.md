# Persisted rollback policy

SQL databases can now select rollback-style reader exclusion at creation through
`initialize_with_policy(JournalPolicy::Rollback)` or CLI
`--init --journal-policy delete`. The catalog header stores the policy; each new
connection reads it in a transaction with confirmed cleanup before opening Turso.
Default initialization preserves either existing policy and creates new
databases with the previous WAL-compatible policy. Explicit initialization
refuses a different existing policy.

Legacy header `[1]` means WAL. Header `[2,0]` means rollback policy; `[2,1]`
encodes WAL in the newer format. Previous readers reject the newer header.
Policy creation, catalog creation and dialect cookies commit together. The
initializer cannot perform a mode transition. Runtime mode switching remains
disabled because it needs ownership for active and idle connections, in addition
to transaction reader exclusion.

Rollback-policy writes acquire Reserved ownership before their first private
effect, including empty or zero-row writes. EXCLUSIVE requests reader exclusion
before changing SQL transaction state. A fresh refused candidate aborts and
releases its partial gates. An existing reader retains its candidate and Pending
gates. An already admitted writer does not strengthen its reader lock merely
because it receives BEGIN EXCLUSIVE.

The pre-commit callback requests exclusion before consuming the staged session.
Explicit COMMIT and outermost RELEASE preserve identity, private rows and marks
on BUSY. The frontend retries admission through its busy handler without replaying
DML. If an automatic write's handler declines, rollback releases its gates and
a subsequent caller step can restart the statement. Unknown completion retains
the original transaction identity and fences the connection.

SQL write state is separate from the captured KV source. A captured reader also
uses a private staged session. After its failed EXCLUSIVE, a read-only COMMIT or
ROLLBACK can retain Pending while a sibling reader remains open. The adapter
releases its private marks but keeps that candidate until the last reader ends.
A writer rollback releases Pending even when its sibling reader survives.

## Qualification

The storage header test first failed against the previous decoder. All 22
storage tests now pass, including persistence, legacy
decoding, malformed headers, namespace isolation, conflicting initialization and
rollback at every failed creation write. Strict storage Clippy passes.

Three native SQL histories first failed against metadata support with the old
WAL admission behavior. Fresh EXCLUSIVE incorrectly succeeded, an empty writer's
commit ignored foreign readers, and automatic RETURNING committed instead of
returning BUSY. The fixed adapter passes all 12 new native histories. They also
cover retained-source exemption, savepoint retry, pending read-only completion,
ordinary writer contention, namespace isolation, dropped or reset busy waits,
policy persistence through both-engine restart, and exact-ID resolution after a
lost commit reply.

The new pinned SQLite 3.50.4 oracle asserts eight groups of matching rollback
histories. All pass. It runs through `--check-rollback-policy`, included in SQL
adapter and oracle CI. The CLI creation test first failed because the option did
not exist. It now passes creation, ordinary reopen, refusal to switch policy and
rollback on EOF. Invalid policy options fail before storage opens.

Full qualification passes 22 storage tests, 61 native SQL histories, six SQLite
differential cases and 69 linked KV histories. CLI checks pass one unit test,
11 histories with test hooks, ten production histories, strict Clippy and the
production dependency check. Strict SQL and storage Clippy also pass.

The storage, adapter and CLI runs are `20261129T233605-HKnqBz`,
`20261129T233647-GAIIWq` and `20261129T234648-0Ae1Zs` under
`/var/tmp/mako-turso-sql-build/runs`. All 5386 frozen inputs still match the
qualified source, based on `e704f22fbab9536798870a95e80a7bec3981ffeb`.
The 432 unchanged runtime inputs and 351 upper-gate inputs match the previous
checkpoint. That gate passed 114 stages. Its report hash is
`354d218d628aa11a000dfdc3c5de68d885c20d1b93425ca573ac750ac769e6dc`.
The [artifact manifest](rollback-policy-logs.sha256) records 49 artifacts,
including the failed histories and preserved fixture hashes.

Explicit formatting checks pass for the changed Rust files, along with shell
syntax, Python parsing and whitespace checks. The initial workspace-wide format
check also traversed unchanged dependencies and reported existing formatting
differences; it did not modify them.

Turso's fifteen-patch source remains
`66354d8e671c4df181a9a5a999046746311f2568`, retaining the prior core and corpus
qualification. No native participant, protocol or physical engine source changes
are included in this checkpoint.

This checkpoint covers a fixed rollback policy reporting `delete`. It does not
implement runtime switching, PERSIST, TRUNCATE, MEMORY or OFF, nor does it claim
complete SQLite compatibility or broader distributed SQL recovery.
