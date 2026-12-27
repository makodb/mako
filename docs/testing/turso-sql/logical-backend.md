# Logical backend session checkpoint

Phase 1b routes ordinary SQL through a connection-owned logical storage
session. Turso still parses, plans and executes SQL. The selected backend owns
catalog records, row and index cursors, metadata and transaction effects.
This checkpoint uses an instrumented model; it does not connect to Mako yet.

The change is tracked as
[`0002-add-logical-backend-sessions-and-catalog.patch`](../../../dependencies/turso/0002-add-logical-backend-sessions-and-catalog.patch).
It follows patch 1 and produces Turso tree
`97c86ba6b11c2d50dfc179e3be219d45f9968d09`.
Patch SHA-256: `5e3db3db1809b25c3af785e41f4f0880b6a6a5a9bee76a69668be7b4fce46099`.

## Behavior

`storage::logical::{Backend, Session, Tree}` describes backend connections,
transaction begin/upgrade, cursor creation, logical tree allocation and removal,
catalog cookies, savepoint marks and transaction completion. A session owns
all cursors in one transaction. Yielding methods must resume their original
operation; uncertain commit outcomes must remain owned by the backend and
fence reuse. The concrete Mako implementation and outcome identity contract
remain phase 2 work.

`Database::open_logical` creates an in-memory SQL execution context and attaches
a backend session to each connection. The main pager rejects transaction
begin, page reads and header access once the session is attached. Temporary
execution buffers remain local. Ordinary persistent table and index opcodes
select the logical backend before native page operations.

Schema refresh reads the catalog cookie and catalog rows in the same backend
transaction. Metadata errors propagate. Catalog mutations, tree allocation
and rows use the same session. Schema cache publication follows successful
commit; transaction and statement rollback restore their schema snapshots.

The executor records a pending logical commit in its existing commit state.
An explicit COMMIT that yields can then resume after auto_commit has changed,
without being mistaken for a new COMMIT outside a transaction.

## Validation

Use the container and toolchain recorded in [baseline.md](baseline.md).
Reproducible commands from the repository root inside the container:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh model
SQL_BUILD_DIR=/build bash ci/sql.sh core
SQL_BUILD_DIR=/build bash ci/sql.sh conformance
```

The model tests exercise SQL through the public connection API. Its table and
index records live in an independent whole-image store, with snapshot copies
and commit version checks. It does not use a native B-tree or MVCC store.
Index comparisons use Turso's record comparator. The model is a test oracle,
not a proposed production storage implementation.

Seven focused tests cover:

- Create, insert, count and catalog reload in a fresh Database instance.
- Unique index creation, indexed update/lookup and indexed scans after deletion.
- Full rollback of row and schema changes, including reopen.
- Statement rollback after a multirow insert partially executes and then fails
  a unique constraint, preserving earlier work in the transaction.
- Catalog read failure without treating it as an empty schema.
- Tree allocation and both implicit and explicit commit with injected I/O
  yields, checking exactly one allocation and one publication per write commit.
- Rejection of main-pager reads and header access while logical SQL succeeds.

| Check | Result |
| --- | --- |
| Model integration tests | Seven passed, no failures |
| Native Turso core suite | 1,870 passed, nine ignored, no failures |
| Upstream SQL corpus | 23,360 passed, 873 skipped, no failures; 95.68 seconds |
| Formatting | All changed files pass rustfmt with child-module traversal disabled |
| Fresh source replay | Both patches apply and verify in `/build/turso-replay-1b-final` |

The core and SQL regression runs used tree
`00032ec4891bf0e19b2588dd7a927d137a613fba`. The final formatting pass only
reordered the new module declarations in `core/storage/mod.rs` and
`tests/integration/mod.rs`. Model tests were rerun against the final tree.
Native SQL behavior was unchanged by those two declaration moves.
Corpus exclusions are unchanged from the baseline.

Raw logs remain under `/var/tmp/mako-turso-sql-build` on the host.
[logical-backend-logs.sha256](logical-backend-logs.sha256) records checksums and
relative paths, including initial failures. Mako runtime and protocol source
were unchanged, so unrelated engine and protocol gates were not repeated.

Initial failures exposed a missing schema-cookie cache update, missing schema
reload on fresh connection compilation, and statement rollback still entering
the native pager. Those failures are retained in the raw logs. They pass with
the logical schema refresh and statement marks in this patch.

## Remaining phase 1 work

This is an experimental dependency entry point. It is not exposed by a Mako
binary or library. Phase 1 remains open.

- Implement named savepoints, cancellation and active-statement lifetime rules.
- Reject unmapped persistent attachment paths before they can use native
  storage. Integrate TEMP transaction behavior separately from sort buffers.
- Audit maintenance, raw page/WAL APIs, backup, blob I/O, specialized indexes,
  schema helpers and extension paths. Every persistent operation needs backend
  dispatch or an explicit unsupported error until its implementation exists.
- Consolidate native and logical dispatch behind the storage contract while
  preserving native fast paths. The native backend currently retains its
  existing implementation and passes through the default branches.
- Qualify the remaining yielding operations and cleanup failures before the
  production adapter uses this contract.

The compatibility inventory is unchanged. Passing ordinary model SQL is not
full SQLite compatibility, durable recovery, or a distributed transaction proof.
