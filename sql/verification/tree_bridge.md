# From SQL tree operations to the logical image

[verified.rs](../../crates/mako-sql-storage/src/verified.rs) is built by
Cargo in the storage crate and by Verus as `tree_verified`. The
[bridge proofs](tree_bridge.rs) connect its postconditions to
[the SQL image](storage.rs) and [decoded KV overlay](refinement.rs).

| Production path | Checked property |
| --- | --- |
| `Root::position` and `Root::seek` | The fallible scan stops at the lower or upper bound. The chosen entry, if present, satisfies directional seek over the node, including prefix ties. |
| `Tree::put`, `Root::insert`, `Root::remove` | The entry vector changes at exactly the requested slot. With a decoded in-order frame, the primary edit represents the row delta. Two secondary splices remove the prior projection and install the new one, including key movement and partial index exclusions. |
| `Root::split`, `merge`, and deletion rotations | The median partitions a full child into two equal halves. Promotion inserts the separator and right child. Merge and rotation preserve concatenated in-order entries and child pointers, and valid arity. |
| Create, import, clear, destroy | Root allocation is monotone and detects exhaustion. Equal encoded metadata, live-root prefixes or retirement keys imply equal scopes, IDs, tags and generation fields. Fresh-root creation preserves the allocator upper bound and the decoded DDL overlay when the statement stages its cookie. |
| Storage `atomic` and resumable import `undo` | Success carries the operation's effect. An ordinary body or mark-release error restores the original private image. A rollback or cleanup-release failure returns a cleanup error. |

## Boundary conditions

* The adapter supplies stable comparisons. A prefix query can group multiple
  keys, provided skipped entries form a prefix. The search proof concerns
  each node. It relies on the caller to follow the selected child and
  retain the best ancestor candidate.
* The decoder supplies valid entry and child arrays, fixed-width scope and
  root bytes, fresh object identities, and a faithful in-order expansion.
  The primary frame contains no other copy of the changed row. The index
  frame contains no other entry for that row. SQL supplies the old and new
  projections and checks uniqueness. The proof tracks membership. It does
  not establish the entire on-disk tree invariant after arbitrary recursion.
* The savepoint trait treats the private KV bytes as its image. Opening or
  releasing a mark leaves those bytes unchanged. A failed release retains
  the mark. Rollback restores its saved bytes on success. Nested operations
  preserve the enclosing mark. Allocation IDs, read dependencies and
  external resources lie outside that image. The provider must fence a
  cleanup failure. The Rust adapters, comparator implementation, KV codec,
  full tree traversal and distributed durability require separate validation.
* A schema cookie is staged by the SQL statement that creates a root.
  A bare storage `create_tree` call allocates the tree independently.
  The DDL lemma combines a consistent table and fresh root with the
  statement-level cookie change.

The [tree tests](../../crates/mako-sql-storage/tests/trees.rs) exercise
custom comparators, split and merge faults, rollback and release faults,
generation retirement and catalog savepoints. The new release-failure case
checks restoration of the catalog while retaining an earlier private write
and an enclosing mark. A second case checks both nested cleanup errors.
