# Runtime limits draft

The integrated frontend still aborts in `sqlite3_limit`. An isolated draft
replaces that stub with connection-owned limit state and begins enforcing the
limits in SQL preparation and execution. It is not part of the feature
branch's frontend patch series yet.

The reference is the pinned SQLite 3.50.4 library. Its twelve limit categories
are the contract for this checkpoint. SQLite's current
[category list](https://www.sqlite.org/c3ref/c_limit_attached.html) includes
newer categories, so the probes use the pinned header and library.
The [API contract](https://www.sqlite.org/c3ref/limit.html) requires returning the
previous value, leaving a limit unchanged for negative input, and clamping
increases to its compile-time bound.

## Current evidence

The first baseline aborts in all twelve probe groups. The expanded baseline
adds a SQL-length case after schema initialization and enables Turso's
experimental features for ATTACH. It retains the original failures.

The second draft builds and matches eight reference groups:

- Limit defaults, changes, bounds, invalid categories, connection isolation and
  preservation of prior diagnostics.
- Column counts in SELECT, wildcard expansion, VALUES, CREATE TABLE, CREATE
  INDEX, ORDER BY, GROUP BY, UPDATE and ALTER TABLE.
- Compound SELECT terms, including the zero setting and VALUES distinction.
- Numbered, anonymous, named and mixed bind variables.
- Function argument counts, including functions compiled as control flow.
- LIKE/GLOB pattern byte lengths and the error before a NULL text operand.
- Trigger depth, statement rollback and a subsequent successful write.
- Attachment count, continued use of an existing attachment after lowering
  the limit, and detach.

The same C consumer compiles against both the pinned SQLite header and the
draft's public header. Strict C binding Clippy passes. These are standalone
frontend probes; native Mako qualification and broader frontend regression
checks have not run for this draft.

## Remaining enforcement

Five probe groups still differ: cold and initialized SQL-length checks,
expression depth, instruction budget, and value/record length. Accepting a
setting does not qualify its enforcement.

SQL-length handling must stop at the first statement and preserve tail
behavior. The reference also distinguishes cold schema initialization from an
already initialized connection at very low limits. Value limits must cover
allocation, bindings, callback results, expressions and encoded rows, with
correct failure timing and cleanup.

The parser currently caps expression depth at 100 to protect the recursive
translator's stack. SQLite's default is 1,000. Raising that cap requires stack
safety work and boundary tests. The instruction budget also needs a defined
relationship to Turso's own program representation; matching a reported value
does not establish a memory bound.

Prepared statements, schema refresh, views/triggers, callback changes and
default-limit boundaries need additional cases before integration. No full
compatibility inventory entry is closed by this checkpoint.

## Source and records

The draft is `/build/turso-limits-draft` in the development container. Its base
is `39ac8bc68ca8c4388a0386d8e1d5b371c5f08def`, with the same frontend tree as
the integrated 89-patch BLOB/raw-TEXT checkpoint. The directory is mounted at
`/var/tmp/mako-turso-sql-build/turso-limits-draft` on the host.

Records under `/build/logs` retain source hashes, commands and outputs:

| Record | Evidence |
|---|---|
| `sql-limits-draft-base-01.json` | Clean draft base and feature-branch identity |
| `sql-runtime-limits-before-01.json` | Twelve baseline aborts and reference observations |
| `sql-runtime-limits-draft-result-01.json` | First draft; five matching groups and remaining failures |
| `sql-runtime-limits-before-02.json` | Corrected ATTACH setup, initialized SQL-length reference, sixth matching group in the unchanged first draft |
| `sql-runtime-limits-draft-result-02.json` | Eight matching groups, five mismatches, public-header compilation and strict binding Clippy |
| `sql-runtime-limits-checkpoint-01.json` | Exact draft tree, complete patch and qualification identities |
| `sql-limits-mainline-01.json` | Mainline fetch at this checkpoint; already an ancestor |
