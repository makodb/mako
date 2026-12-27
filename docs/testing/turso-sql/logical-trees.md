# Logical SQL trees and catalog format

`mako-sql-storage` implements comparison-aware B-trees over a transactional KV
session. The crate uses the pinned Verus standard library for its
[verified tree operations](../../../sql/verification/tree_bridge.md).
It owns no runtime, physical engine,
threads or transaction coordinator. Its provider supplies a stable view,
read-your-writes, dependency tracking, private savepoints and atomic completion.
The SQL frontend supplies a stable total-order comparator, including collations.
Prefix comparators are supported for read seeks.

The first implementation supports insert/replace, delete, forward and reverse
strict/inclusive seeks, first/last and count. It splits full nodes, borrows or
merges underfull children on deletion, and shrinks an empty internal root.
Each mutating operation owns a private savepoint. Storage, capacity and
comparison errors restore the pre-operation image. Cleanup failure preserves
both errors and requires the provider to refuse further use.

This is the generic storage algorithm, not yet a Turso-to-Mako adapter. The
in-memory test provider and its copied snapshots are test oracles only. Actual
SQL comparison, distributed sessions and engine snapshots still need integration.

## First format

The key prefix is `MKSQL` plus format byte 1 and a 16-byte database namespace.
The following fields use big-endian encoding. Object IDs are 32 bytes, unique
across transactions and rollback. The future Mako provider will compose them
from the original transaction identity and a counter that never rolls back.

| Kind byte | Remaining key fields | Value |
| --- | --- | --- |
| 0 | Control tag, optional cookie number | Header, next tree ID or signed cookie |
| 1 | Signed positive tree ID | Format, table/index kind, generation ID |
| 2 | Tree ID, generation ID, object kind, object ID | Node, long ordering key or record value |
| 3 | Tree ID, retired generation ID | Empty GC job |

Physical keys are at most 96 bytes. A tree uses a fixed all-zero root node ID
within its unique generation. Nodes have at most 15 entries and 16 children.
Each entry stores its record identity and either a complete ordering key of at
most 64 bytes or a reference to a separate key object. The largest encoded node
is 1,970 bytes. Values always live separately. Updating an unchanged ordering
key writes only its value object; it does not update a root, count or allocation
record shared by every ordinary writer.

Table rowids use sign-bit-flipped big-endian 64-bit encoding. Index records will
use Turso's SQLite record comparator, not physical byte-key ordering. Stored
keys and values currently have an explicit one-MiB capacity. Exceeding it returns
a capacity error before effects. Chunked larger records remain required for the
full SQLite target. Tree traversal rejects cycles on its path and depths of 64
or more. Decoding checks versions, lengths, node arity, local identity reuse,
occupancy, missing objects and trailing bytes.

Database initialization creates catalog tree 1 and the next-tree allocator in
the caller's transaction. It refuses a nonempty namespace without a valid
header. Tree IDs are never reused after a committed allocation; a savepoint can
roll back an unpublished allocation. Generation/object IDs must never be reused.
Schema cookies and catalog records share the same transaction as ordinary rows.

Clear replaces a tree generation and publishes a GC job in three writes. Drop
removes its metadata and publishes a GC job. Neither operation deletes every
old record in one transaction. GC removes a bounded batch from one retired
generation, verifies that it is not current, and retains the job until the
generation is empty. A tree handle reloads metadata in the caller's view for
every operation, so clearing through another cursor cannot leave it using a
cached generation. Retained physical snapshots must keep older records alive
while reclamation deletes their current versions.

The SQL namespace is not exposed through a production connection yet. The
adapter must enforce namespace ownership before raw Rocks/KV clients and SQL
clients can share it.

## Tests

`SQL_BUILD_DIR=/build CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
bash ci/sql.sh storage` passed all 16 tests and strict all-target Clippy using
Rust 1.97.1 in the build container. The suite includes:

- 7,500 deterministic randomized mutations checked against a `BTreeMap` oracle,
  with seek results and structural invariants checked after every mutation.
- A separate format parser checking occupancy, all references, ordering, equal
  leaf depths, record ownership and absence of unreachable objects.
- Multi-level growth and complete deletion in both directions, including root
  shrink, plus signed rowid extremes and binary keys longer than native keys.
- Case-insensitive replacement, prefix seeks across internal nodes, and moving
  comparator-equal keys between inline and separate storage.
- Failure at each write in a split, merge, catalog initialization, create,
  clear, drop and GC, plus a comparison failure after a private root split.
- Savepoint restoration of schema/cookies/allocation, namespace isolation,
  bounded reclamation with old model readers, and corruption refusal.
- 2,000 malformed node byte strings checked for panic-free reads and failed-write
  rollback, plus preservation of both operation and cleanup errors.

The first compile found two ordinary mutable-borrow errors; they were corrected.
The first strict Clippy run found a test-only `is_multiple_of` suggestion; it was
applied. Both failed logs remain with the passing results.

All 89 upper stages passed in 211.201 seconds under the unchanged 300-second
limit. They include 202 distributed protocol scenarios, 44 workspace tests,
30 sharding tests, 61 protocol proof obligations and the negative controls.
This gate checks the existing Mako boundaries; it does not prove the new B-tree
algorithm. The storage model suite above is a separate SQL gate and took
25.01 seconds. Formatting and `git diff --check` also passed.

The storage run is `runs/20261129T121403-jHH8er` and the upper report is
`mako-upper/upper/runs/20261129T121505-w5favmyw/report.json`. Both remain under
`/var/tmp/mako-turso-sql-build`. The recorded upper inputs and the new storage
source manifest matched after qualification. Log and manifest hashes are in
[logical-trees-logs.sha256](logical-trees-logs.sha256).

Turso sources and physical adapters are unchanged. Their previous SQL/native
qualification remains recorded in earlier checkpoints and was not repeated here.

Next connect the algorithms to shared Mako sessions and Turso record comparison,
then run SQL schema/index histories against SQLite and durable Mako storage.
