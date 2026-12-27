# Runtime journal-mode transitions

SQL connections can switch between WAL and the DELETE, PERSIST, TRUNCATE and
MEMORY rollback variants. Mako stages the persistent policy header in the same
transaction as any joined table or schema writes. Turso's normal statement
completion commits it; reset, finalize, interruption and explicit rollback use
the existing transaction ownership rules. The frontend callback never commits
inside the journal opcode, and Mako remains the only durable commit authority.

The adapter tracks the connection's reported mode, its current transaction's
effective concurrency policy and its original WAL membership separately.
A transition can report its new mode at the first result row while the durable
header remains private. A rolled-back transition keeps that reported mode
until actual storage access refreshes the header. Correcting a stale report
can therefore own a read transaction, while a true header change owns a write
transaction. Turso records either ownership before allocating the result value.

Mode changes reserve the writer and exclude actual readers. Leaving a durable
WAL policy also excludes other WAL connections, including idle members. The
candidate binds the caller's original completed connection lease; retries do
not replace that source. A failed admission cleans up its candidate and keeps
the old membership. A successful header transition disengages the connection
after either commit or undo. A reader joined to that transition retains rollback
concurrency even when the header has become WAL.

Opening a connection alone is lazy. The first successful schema probe reads
the policy and establishes membership where needed. Later internal preparation
probes remain certified but do not refresh the reported mode or reengage WAL.
Actual table access performs that refresh. Loss of an original lease fences
the connection permanently; a later operation cannot silently reacquire it.

The SQLite 3.50.4 oracle now asserts 96 histories in 11 groups. These distinguish
open, prepared, active and idle connections; cached policy from the durable
header; dirty-write precedence from transaction guards; and literal statements
from storage readers. The native SQL tests also cover lost commit replies,
participant restart and a 35-second idle lease interval. The CLI test switches
policies across process reopen and rejects a change inside a clean transaction.

Qualification passes:

- 26 logical storage tests and 71 frontend model cases.
- 1,874 Turso core cases, with nine existing ignores.
- 23,360 upstream SQL corpus cases, with 873 existing skips.
- All 92 native SQL histories and six differential cases on each storage engine.
- One CLI unit case, 12 hook-enabled process cases and 11 production process
  cases on each engine, plus production dependency and strict Clippy checks.
- Strict storage and adapter Clippy, patched-source replay and component
  accounting checks.

The source was frozen at implementation tree
`a7f757a1fd4a7e69f3e51d6bdbe062bdea2085f6` over `c0a6e0fd4` for the full native,
differential and CLI run. Turso's 18-patch tree is
`35c9eed04c117e0ad1951211026dc1af1b0f47dd` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`.
The [artifact manifest](journal-transitions-logs.sha256) retains inputs, source
patches, commands, passing logs and failed controls under
`/var/tmp/mako-turso-sql-build`. Final source hashes match the frozen inputs.

The initial native control fails because the old implementation rejects a
class change. One model control exposes missing transaction ownership.
Other initial failures were test corrections: the tests imported a private
reexport, treated an already-completable yield as pending I/O and expected an
interrupt error instead of the public `StepResult::Interrupt`. Those are not
claimed as production regressions. The corrected model holds an explicit
pending completion before resuming the original transaction.

OFF and SQLite's abbreviated mode-name handling remain the next step.
The shared KV/runtime protocol and physical engines are unchanged from the
connection-exclusion checkpoint, so their full proof, native and sanitizer
campaigns were not repeated. Participant restart coverage does not establish
SQL lease behavior through Raft failover or complete distributed SQL recovery.
The compatibility inventory remains partial.
