# SQLite application contracts and transactional storage

Run the complete check inside the build container from the repository root.

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh formal
```

The [driver](../../scripts/sql/verify_spec.py) needs Rust 1.97.1 and the same
checksummed Verus release as the upper-layer proofs. It downloads the archive
on a cold cache, checks the digest on every run and extracts a fresh copy.
The check runs independently of the SQL build, the KV mock and live servers.
The [verification record](../../docs/testing/turso-sql/formal.md) includes a
separate C probe and explains the two confirmed implementation differences.

## Production implementation

The [milestone plan](../../docs/plans/turso-sql-implementation.md) extends
the specification to the native Mako interface. Each of the 14 functions
in [mako_sql.h](../mako-sql-capi/include/mako_sql.h) has a
[named contract](mako.rs). These cover three runtime calls, four catalog
and attachment calls, and seven diagnostic and recovery calls.

Cargo and Verus compile the same Rust bodies in five modules. The check
loads these files directly, verifies their published contracts, checks the
Verus per-function report, and checks for their use from the adapters.
The count below excludes proof harnesses, ghost functions, and the imported
STO protocol. One executable helper may serve multiple public calls.

| Production code | Functions | Checked behavior and assumptions |
| --- | ---: | --- |
| [C binding](../mako-sql-capi/src/verified.rs) | 14 | [Registration, ownership, access, diagnostics and resolution](mako.md) |
| [KV journal](../../crates/mako-kv/src/staged/verified.rs) | 12 | [Admission, rollback, release, poison and completion](journal_bridge.md) |
| [Storage trees](../../crates/mako-sql-storage/src/verified.rs) | 12 | [Node edits, catalog keys, ordering and atomic cleanup](tree_bridge.md) |
| [SQL session](../mako-sql/src/verified.rs) | 9 | [Range bounds, generation, savepoints, execution and cleanup](session_bridge.md) |
| [Outcome classification](../../crates/mako-kv/src/error_kind.rs) | 1 | [Commit, abort and uncertainty across the KV, session and C APIs](session_bridge.md#transaction-completion) |

The public contracts, executable postconditions and bridge proofs answer
different questions. For example, the production journal pops actual map
entries. Its bridge proves the effect on a decoded transaction when the
provider tokens and maps correspond. The native tests exercise the callbacks
and concrete storage that supply those inputs. The adapter wrappers,
raw pointer handling, storage decoding and the full Turso VM still require
separate assurance. Source checks guard against accidental removal or
disconnection. They cannot prove every call site passes the right arguments.

## Application contract

The [inventory](../../docs/testing/turso-sql/c-api-audience.tsv) defines the
scope. Every application function exported by both engines has one public Verus
specification with the same name. Search for `fn sqlite3_step(`, for example.
The [nine unexported application calls](../../docs/testing/turso-sql/c-api-symbols.md#unsupported-application-functions)
and the extension and management groups are outside this specification.

| Area | Exported | Contract and assumptions |
| --- | ---: | --- |
| Connections and errors | 14 | [Connection](connection.md) · [model](connection.rs) |
| Connection settings and callbacks | 10 | [Connection](connection.md) · [model](connection.rs) |
| Transaction state and changes | 8 | [Connection](connection.md) · [model](connection.rs) |
| Statements and parameters | 39 | [Statement](statements.md) · [model](statements.rs) |
| Rows and metadata | 23 | [Statement](statements.md) · [model](statements.rs) |
| Application utilities | 28 | [Utilities](utilities.md) · [model](utilities.rs) |
| BLOBs and data transfer | 13 | [Transfer](transfer.md) · [model](transfer.rs) |
| **Total** | **135** | |

A specification can be a pure observation, a state transformer, or a relation
over inputs, outputs, return code and post-state. A relation must hold for a
valid call. Fields carried over by a struct update are unchanged. The notes for
each module describe valid handles, encoded arguments, imported events and
invalidated borrows. `recommends` documents the domain of a mathematical
function. Proof obligations use explicit `requires` and `ensures` clauses.

These are contracts for the Mako SQLite interface with explicit compatibility
targets. In particular, the current authorizer contract records refusal.
The result-table contract requires distinct SQL NULL and text values, which
the current binding violates. An export only establishes that a symbol exists.

## Storage and transaction model

1. [Logical storage](storage.rs) maps a registered table number and namespace
   to a schema cookie and logical roots. A record is opaque bytes. The primary
   key is its integer rank under the selected SQL ordering. For a rowid table
   it is the signed rowid. A projection maps a primary key and record to a
   comparison class or excludes the row. A partial index contains precisely
   the included rows. A unique non-NULL class admits at most one primary key.
   Rebuild and single-row edits preserve the index invariant. A seek returns
   the first qualifying entry in the requested direction or EOF on an empty
   range. The proof checks uniqueness of an answer satisfying the contract.
2. [Rowid order](rowid.rs) proves strict order and both inverses for the
   sign-bit transformation over all 64-bit inputs. The driver compares the
   arithmetic with the [storage codec](../../crates/mako-sql-storage/src/lib.rs).
   This uses the standard fixed-width big-endian conversion contract.
3. [Refinement](refinement.rs) interprets a logical image as typed KV cells.
   It distinguishes an unstaged key, a tombstone and a replacement. Point
   staging removes old projections and adds new ones. Schema changes switch
   roots and advance the affected cookie. Changes leave unrelated keys and
   attachments alone. The proof compares the overlay with the image for
   **every** key. A root switch describes reachable cells. The runtime can
   reclaim old physical records later.
4. [Transaction](transaction.rs) uses one attempt across attached catalogs.
   Induction gives the representation invariant after every legal execution
   prefix. Savepoints retain the prior view. ROLLBACK TO keeps the target,
   RELEASE drops it and nested marks, and new marks never reuse an old token.
   ABORT restores the statement mark, FAIL retains the completed prefix, and
   ROLLBACK abandons the attempt. A rejected staged write can invalidate a
   cursor without changing the private data. Failed cleanup poisons the
   attempt. Epochs record invalidation order, with successful allocation and
   counter advancement as premises.
5. [Journal](staging.rs) proves that popping the finite-map undo log used in
   the [staging algorithm](../../crates/mako-kv/src/staged.rs) restores any
   earlier mark, even after repeated writes and deletes to the same key.
   The proof instantiates the generic map at the logical cell layer. The
   representation of the two endpoint maps is a premise.
6. [Protocol](protocol.rs) imports Mako's production
   [OCC theorem](../../crates/sto-core/src/protocol/verified/occ.rs) and
   [two-phase coordinator](../../crates/sto-core/src/protocol/verified/two_phase.rs).
   The verifier checks the production code and a harness binding a frozen
   attempt and owner to a pending coordinator. A confirmed commit requires
   preparation and no veto. Every key shares the same decision. Abort selects
   the initial view. Pending gives no resolved view. Installation at a prepared
   participant requires confirmation and successful apply. A lost reply
   leaves the client uncertain even if the durable decision exists. Only a
   confirmed record for that attempt can resolve the uncertainty.
7. [Composition](api.rs) checks selected calls across modules, including
   statement ABORT and reset, a confirmed COMMIT with a retained read cursor,
   finalizing the last child of a zombie connection, and a private BLOB edit.
   The dispatcher supplies the operation, owner, statement and attempt.
   `SQLITE_DONE` alone cannot establish a commit. Constructive examples
   exercise a real image change and undo, a unique index with NULLs, and the
   distinction between NULL and the string `'NULL'`.

## What the proofs rely on

The abstract serial view is the cut at a decision. Visibility during partial
installation relies on retained protection and the STO history contract.
The OCC bridge takes a validated observation region and a decoder for cells
derived from that region. Absence, including a committed deletion, is part of
that observation. The private overlay takes priority over the serial base.

The adapter must supply a correct parse, plan, statement classification,
record codec, projection and collation order, schema conversion, mapping of
savepoint names to live tokens, transaction identity and observation coverage.
In particular, the typed KV model abstracts over page splits, chunking and
generation reclamation. Correct vote collection, durable acknowledgements,
routing, crash recovery, and statement cleanup are obligations of the
corresponding implementations. The proofs do not establish crash liveness,
C pointer validity, or equivalence of every Turso execution path to SQLite.
Keep the C, SQL, storage, concurrency and recovery tests as separate checks.
