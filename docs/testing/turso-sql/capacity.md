# Logical allocation controls

The storage layer records each tree's live encoded bytes and a transactional
allocation ledger. Logical page units include node, external-key and value
payloads. They exclude KV key prefixes, control records, old versions and retired
generations. Counts describe the logical SQL image and can differ from SQLite
file pages or physical Mako storage. This checkpoint used header version 4 and
tree metadata version 2. The later [auto-vacuum change](auto-vacuum.md) uses
header version 5. Earlier development headers are rejected.

`page_count` and `freelist_count` read the certified catalog view. Deletion makes
units reusable without reducing the allocation high-water count. Tree mutation
charges the final image after rebalance; temporary copies cannot cause a false
FULL. Savepoints and rollback restore allocation with the data. Integrity checks
recompute tree bytes and the database ledger independently.

`max_page_count` belongs to one catalog on one connection. It survives rollback
and resets on reconnect. Other connections may grow the database beyond that
local limit; the observed allocation becomes its new floor. Invalid and zero
arguments query the setting, while positive integer requests clamp to the
supported range. Prepared getters retain their original view; setters execute
when stepped. An uncertain commit fences both under the original outcome ID.

FULL follows SQLite's statement-journal decision. A failing statement with a
journal discards only that statement's effects and preserves earlier work.
Without one, FULL rolls back the transaction across all catalogs. This applies
to triggers and RETURNING and is independent of OR FAIL constraint handling.

The checkpoint passes 50 storage tests and strict storage Clippy. Ten pinned
SQLite histories preserve 202 SQL steps and each connection's transaction state.
Both Mako engines pass 24 focused native histories and strict SQL Clippy. These
include restart, original-view reads, unknown-commit fencing, format ownership,
and the SQLite reference histories. The corrected frontend passes 175 logical
models, 1,874 core tests and 24,150 native SQLite SQL cases. Nine existing core
ignores and 873 SQL skips remain; this run does not cover PostgreSQL dialect tests.

Evidence is in `/build/logs/sql-capacity-qualified-02.json` and
`/build/logs/sql-capacity-frontend-native-qualified-02.json`, tied to 952 frozen
inputs and frontend tree `ec1189a8b147744c3522909c12978205de6f2712`.
The two native executables are archived as gzip files under
`/build/artifacts/sql-capacity-02`. The storage source is unchanged from the
50-case first run, which record 02 explicitly reuses.

The original candidate incorrectly rolled back every transaction on FULL.
Its trigger/RETURNING fixture failed on transaction state and retained rows.
The failing executable, input hashes and history are preserved through
`/build/logs/sql-capacity-failed-01.json`. The corrected model compares eight
trigger/RETURNING/conflict combinations directly with SQLite. An earlier storage
regression rejected deletion because it charged transient rebalancing copies;
`/build/logs/sql-capacity-delete-baseline-01.log` retains that failure.

Full SQL composition with the private-pager and renewal changes is the next
gate. The broader Mako SQL corpus, application API, recovery, sanitizer and
performance/package work remain part of full SQLite compatibility.
