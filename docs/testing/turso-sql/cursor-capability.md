# Cursor pager capability checkpoint

Phase 1a passed. Turso logical cursors can now report that they have no pager.
The native B-tree, MVCC and materialized-view cursors still report their
existing pager. The executor checks the capability before page-only work.

The change is tracked as
[`0001-allow-logical-cursors-without-pagers.patch`](../../../dependencies/turso/0001-allow-logical-cursors-without-pagers.patch).
It applies to the pinned Turso revision and produces tree
`cea7a8765ff78203533832b482777cda6a55af60`.
Patch SHA-256: `518a33b7d03d636eeeacb4f78e8ac2dd9bdd6c557a502a4d09958066a16a37a4`.

`CursorTrait::get_pager` returns `Option<Arc<Pager>>`, with `None` as its
default. A logical cursor no longer needs a dummy pager or a panicking method.
Native tree clearing invalidates only cursors sharing its pager. `OpenDup`
and the existing MVCC synchronous page-I/O fallback return an explicit error
if used with a cursor that has no pager.

## Validation

Tests used the container and toolchain recorded in [baseline.md](baseline.md).

| Check | Result |
| --- | --- |
| Regression before implementation | Accessing the mock logical cursor's required pager panicked with `MockBTreeCursor::get_pager should not be called` |
| Core suite after implementation | 1,870 passed, 9 ignored, no failures |
| New regression | Registers a dynamic cursor without a pager, reports `None`, resumes an I/O yield and reads a record |
| Full upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 97.17 seconds |
| Formatting | `rustfmt --edition 2021 --check` passed for the four changed source files |
| Fresh checkout replay | Applying and verifying the tracked patch produced the same tree in `/build/turso-replay-1a` |

The regression initially called the old pager accessor to reproduce its panic.
After the API change it also asserts that the returned capability is `None`.
The SQL corpus uses the same selections and exclusions as the baseline.
Mako application and transaction source were unchanged, so this checkpoint
did not rerun unrelated native engine or protocol gates.

Raw logs are under `/var/tmp/mako-turso-sql-build` on the host.
[cursor-capability-logs.sha256](cursor-capability-logs.sha256) records checksums
and relative paths. An intermediate compile failure and its runner log remain
in `logs/logical-cursor-core-initial-compile.log` and
`runs/20261129T043428-RCc9SB/runner-build.log`; the final checks above used the
corrected tree recorded here.

## Remaining phase 1 work

This is the first extraction step. Other pager-specific cursor callbacks
remain, and no SQL operation yet uses Mako storage. Add the backend session,
catalog metadata and transaction lifecycle contract next. Route ordinary
table/index operations and schema changes to an instrumented model, and test
commit, rollback, savepoints, metadata failures and resumed operations.
Keep persistent user data out of the native pager when that backend is selected.
