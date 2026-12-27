# Turso storage boundary inventory

Inspected upstream revision `a574b02af3fd637a620b62525c6b62250c887654`.
Paths and line numbers below refer to that revision. This inventory guides
the backend extraction. It does not assert that the extraction is complete.

| Entry point | Current storage dependency | Required backend operation |
| --- | --- | --- |
| `core/database.rs`: `open`, `open_async`, `connect_async`, `new_connection` | File header, WAL, pager, MVCC recovery, schema loading | Open shared backend resources and connect independent sessions; load catalog through a transaction |
| `core/connection.rs`: `maybe_reparse_schema`, `force_reparse_schema_inner` | Pager read transaction and page-one schema cookie; special MVCC snapshots | Read catalog generation and catalog records in the same backend transaction |
| `core/connection.rs`: `read_current_schema_cookie_nonblock`, `read_schema_version`, `write_schema_version` | Header and MVCC metadata | Transactional metadata access |
| `core/vdbe/execute.rs:1235`: `op_open_read` | Creates BTreeCursor or MvccLazyCursor from a pager and root ID | Open logical table or index cursor in the current session |
| `core/vdbe/execute.rs:13757`: `op_open_write` | Same cursor selection plus write setup | Open writable logical cursor with shared transaction ownership |
| `core/storage/btree.rs:723`: `CursorTrait` | Logical traversal and records mixed with `get_pager` and peer cursor registration | Split logical cursor operations from pager registration and page access |
| `core/types.rs`: `Cursor::BTree`, `Cursor::Dyn` | Concrete fast path and dynamic path | Preserve native fast path; select backend cursor without a dummy pager |
| `core/vdbe/execute.rs:4497`: `op_transaction`, `op_transaction_inner` | Pager locks, MVCC begin, schema validation, write upgrade | Begin or upgrade a session, verify catalog generation, establish statement rollback mark |
| `core/vdbe/mod.rs:3245`: `Program::commit_txn` | `commit_txn_wal`, `commit_txn_mvcc`, attached/temp transactions | Finalize backend transaction, retain unknown outcome ID, publish schema only after known commit |
| `core/vdbe/execute.rs:5441`: `op_auto_commit` | Explicit transaction state and existing commit machinery | Commit/rollback through selected backend while preserving SQL transaction semantics |
| `core/vdbe/execute.rs:5689`: `op_savepoint` | Pager/MVCC savepoints, schema snapshots, counters | Backend savepoints plus existing SQL state restoration |
| `core/vdbe/mod.rs`: `end_statement`, `abort` | Statement journaling, constraints, interrupted commits | Roll back the statement or transaction as required; preserve uncertain outcomes |
| `core/connection.rs`: `rollback_current_txn_state`, `rollback_manual_txn_cleanup`, `Drop` | Pager/MVCC cleanup, attached state | Abort owned session; do not turn an uncertain commit into an abort |
| `core/vdbe/execute.rs:14020`: `op_create_btree` | Page allocation or MVCC table ID allocation | Allocate a transactional logical tree ID |
| `core/vdbe/execute.rs:14200`: `op_destroy` | B-tree destruction and root relocation | Delete logical tree in the same transaction as catalog edits |
| `core/vdbe/execute.rs:14258`: `op_clear_btree` | Cursor tree clearing | Transactional clear with exact affected count |
| `core/vdbe/execute.rs:15346`: `op_parse_schema` | Re-read sqlite_schema and refresh compiler schema | Read catalog through the current session and preserve rollback snapshots |
| `core/vdbe/execute.rs:15934`: `op_read_cookie`, `op_set_cookie` | Page-one metadata and MVCC schema version | Backend metadata reads/writes; distinguish SQL semantics from file-only fields |
| `core/vdbe/execute.rs:16372`: `op_open_ephemeral`, `op_open_dup` | Local temporary pager and shared cursor state | Keep local temporary storage explicit; never use it for committed user rows |
| `core/vdbe/execute.rs:16816`: `op_count` | Logical cursor count | Count visible logical records under transaction validation |
| `core/vdbe/execute.rs:16888`: `op_integrity_check` | Page structure and freelist checks | Check SQL catalog, rows, and index invariants over Mako storage |
| `core/vdbe/execute.rs`: `op_checkpoint`, `op_journal_mode`, `op_vacuum`, `op_vacuum_into` | WAL, file locking, pages, copying files | Explicit supported mappings or errors until implemented |
| `core/incremental_blob.rs`, index methods, CDC, materialized views, attach and backup paths | Additional direct pager/MVCC access | Audit individually before enabling these paths on Mako |

SQL constraints, index comparison, expression evaluation, and bytecode remain
in Turso. Mako supplies storage effects and transaction outcomes. The existing
MVCC cursor is useful as an example of alternate cursor dispatch, but its
durable log and transaction manager cannot govern Mako-backed tables.

All yielding operations must keep their state across repeated calls. A resumed
opcode must not issue an insert, allocation, commit, or rollback twice. A
cancelled SQL statement must preserve an in-flight transaction's resolution
requirements. The backend extraction needs tests for both rules.

`op_open_read` currently acquires the pager before choosing a cursor. Logical
backend dispatch must precede that access. `op_read_cookie` currently converts
header read errors into zero. Backend metadata failures must propagate rather
than enter that native empty-header fallback. These are required model-backend
failure cases, alongside ordinary table/index and schema transaction tests.

## Mako dependency inventory

At Mako `f5726dcfb5720d55e41345dfd86d84a00fbc9709`, the reusable client contract
is `crates/mako-rocksdb/src/backend.rs`. Its default build depends on `sto-core`
with `protocol`, without native storage or RPC. `runtime.rs` implements the
contract with owned commands sent to affine coordinator lanes.

The contract currently includes Rocks-specific column-family discovery and
write options. It lacks savepoints and an explicit pre-result read consistency
guarantee. Extract generic sessions, outcomes, errors and runtime ownership
into `mako-kv`; keep Rocks options and column-family adaptation in `mako-rocksdb`.
Preserve the existing adapter entry point for downstream implementations.
`mako-storage-api` belongs below coordination and is not the SQL client API.

Before exposing SQL results, qualify repeated point reads, missing-key reads,
range phantoms, read/write skew, and a multi-key scan concurrent with commits.
Commit-time certification alone is insufficient evidence for these reads.

## Extraction audit after checkpoints 1a through 1d

The logical entry point uses a disabled main pager for execution context and
local pagers for ephemeral results. Persistent operations select the session
before native storage. The following disposition is explicit in the fork:

| Operation family | Logical backend disposition |
| --- | --- |
| Ordinary table/index open, traversal, records and count | Backend cursors |
| Catalog cookies, tree allocation, clear and destroy | Same backend session as rows |
| Transaction begin/upgrade, commit and rollback | Backend session with commit resumption state |
| Statement and named savepoints | Backend marks plus SQL schema/counter snapshots |
| Schema reload | Catalog and cookie read in one backend transaction |
| Sorters, ephemeral tables and RETURNING buffers | Local temporary pager with independent layout |
| SQL TEMP tables and ATTACH | Explicit unsupported error before native storage selection |
| IMMEDIATE/EXCLUSIVE reservation modes | Explicit provider callback; both use scoped KV reservations under Mako's fixed WAL-compatible logical policy. Rollback-journal modes remain unsupported |
| Journal mode | Provider callback reports the effective SQL policy without using the execution pager |
| WAL/frame APIs, external restore, checkpoint, locking_mode, synchronous, wal_autocheckpoint and cache flush | Explicit unsupported error at public/SQL entry points |
| Page count/limits, physical integrity checks and VACUUM | Explicit unsupported error pending logical implementations |
| Incremental blob handles and sqlite_dbpage | Explicit unsupported error |
| Specialized index methods and virtual table writes | Explicit unsupported error pending backend-aware integration |
| Read-only virtual tables and catalog metadata queries | SQL execution remains available; native page-table reads are rejected |
| Internal native header/page reads, allocation, dirtying and commits | Main-pager guard rejects access; ephemeral pagers retain native behavior |

Native storage retains its WAL/MVCC state machines and concrete cursor fast
paths. The new Session trait describes logical transactional storage. Wrapping
the native pager in that trait would require duplicating its existing state
machines or introducing connection back-references for schema and statement
state. The extraction keeps native dispatch in place and validates it with
its existing core and SQL suites. Both backends use the logical cursor
interface. This refines phase 1's initial suggestion of a native Session
implementation; it does not change Mako's ownership of distributed storage.

External application-defined SQL functions and read-only virtual table
callbacks remain application code. They are not storage participants in a
Mako transaction. Automatic retry and extension transaction hooks require
separate qualification before deployment. The audit does not establish
SQLite compatibility for currently rejected operations.
