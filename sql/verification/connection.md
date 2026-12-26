# Connection contracts

[connection.rs](connection.rs) models the 32 application exports grouped under
connections and errors, connection settings and callbacks, and transaction state
and changes in the [API inventory](../../docs/testing/turso-sql/c-api-audience.tsv).
Run `verus --crate-type=lib sql/verification/connection.rs` from the repository root
with the repository's Verus toolchain.

The model describes observable states at the C boundary. A pure result is an
observation. A returned connection or a record with a `post` field describes
the state after the call. A field omitted from a Rust struct update is preserved.
Verus checks the stated lemmas about these definitions. The translation from
C pointers, Rust implementation states and executor events to these values
remains a refinement obligation. The proofs alone establish neither memory
safety of the binding nor conformance to the complete SQLite test suite.

## Valid calls

- Calls are serialized on one owner except for interrupts and documented
  same-thread callback reentry. Each successful allocation gets a fresh owner
  number. Inputs obey the C ABI, including nullability, size, encoding, output
  alignment and pointer lifetime. Names and strings contain bytes before the
  first NUL. Function identities are nonzero and their context pointers remain
  valid for the registration lifetime. Address zero denotes a null pointer.
- `recommends` records the intended domain of a specification. Verus functions
  have total mathematical meanings, so these clauses impose no runtime checks.
  Lemmas use `requires` for their hypotheses. Values on invalid domains carry
  no application guarantee. This includes stale handles, concurrent misuse,
  narrowing a count outside its signed range and dereferencing expired borrows.
- `Live` accepts ordinary work. A failed open can return a `Sick` handle for
  diagnostics and closing. `Zombie` has given up its application owner and can
  serve remaining child handles. `Dead` is a ghost record of destruction.
  A repeated close on a retained zombie reports misuse. A dead pointer cannot
  safely be submitted to C again.
- Slot indexes are nonnegative. Names are unique after ASCII folding. The
  executor supplies a finite catalog, distinct client registration orders
  below `next_order`, current limits and supported Boolean settings. Running
  statements are included in the statement count. Callback and result-code
  values obey their SQLite integer types.

## Open, close and borrowed memory

`OpenRequest` is the decoded request after URI and flag parsing. The low access
bits distinguish read-only, read-write and read-write with create. A null name
is normalized to a private memory database. Parser failures and URI read-only
restrictions enter as inputs. `OpenEnv` supplies the initialization result,
fresh owner, canonical main and temp names, registry snapshot, configuration
defaults and any provider failure. Failure codes have nonzero primary codes.
The model separates failure before a handle exists from a diagnostic handle.
[Registry resolution](../mako-sql-capi/src/registry.rs) takes place before
connecting, so later unregistration can leave an earlier open valid.

The close snapshot is taken after the close trace returns. A regular close with
a statement, incremental blob or backup still open returns busy and retains all
client data. An accepted deferred close drains application pointers immediately.
The last child release drops remaining catalog views. `retire` records the end
of access. Rollback I/O during destruction belongs to the storage layer.

A schema change invalidating names or filenames advances `schema_epoch`. A
new diagnostic advances `error_epoch`. The next successful UTF-16 message
request also invalidates the previous wide view. These are conservative
borrow lifetimes, including when a static error string outlives the handle.
`Message::Standard` denotes the entry in the binding's error table and
`Detail` represents supplied diagnostic bytes. Locally generated open and
close errors are normalized to their code. Exact wording, transcoding and
NUL termination require separate tests. The observer runs after any pending
statement diagnostics have been synchronized. A change in the extended result
mask preserves the underlying code, offset and text.

## Callbacks and settings

The nine Boolean database configuration operations use the decoded argument
shape with an optional output pointer. Writable schema additionally requires
a logical Mako connection. The preparation epoch records a configuration
change that can affect statement validity. Limits follow the twelve categories
and bounds in the pinned frontend. Worker threads default to zero.

A busy handler and timeout share one slot. The contention model allows SQLite
to bypass a retry and tracks the remaining timeout budget. A nonzero busy
return requests another attempt. A nonzero progress return requests cancellation.
The executor supplies scheduling, elapsed time and instruction counts. `reentry`
defines the covered nested operations on the same handle. A forbidden operation
lies outside the modeled callback protocol.

**The exported `sqlite3_set_authorizer` refuses registration with `SQLITE_ERROR`.**
The frontend lacks a prepare-time authorization hook. This applies to clearing
a handler as well. The separate `authorization_decision` table illustrates
possible prepare-time decisions without installing an authorizer. See the
[recorded failure](../../docs/testing/turso-sql/serialization.md).

For [client data](../../docs/testing/turso-sql/client-data.md), a pending
`ClientStep` removes the old destructor, invokes it with the old pointer still
visible, then resumes on the callback's resulting state. Allocation failure for
a new entry returns the supplied pointer to its destructor if present.
A recursive close during replacement or close returns busy. The close
`releases` map captures registrations at acceptance. `pop_client` models the
individual reverse-order removals before callbacks. Nested registrations must
be applied between pops. The aggregate release map describes the initial
obligations and excludes any new ones introduced by callbacks. The model
does not prove callback termination.

## Transactions, counts and interruption

The [transaction observer](../../docs/testing/turso-sql/catalog-transaction-state.md)
reports the strongest catalog state for a null schema. A deferred BEGIN can
disable autocommit before taking a view. COMMIT can restore autocommit while
a cursor retains a read view. The executor supplies the set of surviving
readers to `finish_transaction`.

A DML event supplies direct rows, auxiliary trigger or foreign-key rows and
the last successful rowid insert. Replacement victims and writes to a view
itself contribute no rows. An insert without a rowid leaves the saved value
unchanged. A separately reported trigger restores the caller's direct count
and rowid while retaining the nested total. Its effects must be omitted from
the outer event's auxiliary count. Transaction rollback preserves these
connection observations. The executor determines which changes occurred
under each SQL conflict policy.

[Interrupt](../../docs/testing/turso-sql/interrupt.md) publishes a flag.
The first root step after an idle period clears a stale signal. At an active
step a reader preserves the transaction. An interrupted logical writer needs
successful rollback to report cleanup. On rollback failure the result records
the failure and leaves the last observed state as a snapshot. Storage recovery
determines subsequent state. Once Halt begins the existing decision stands.
The model takes the executor phase and cleanup outcome as inputs and does
not prove interrupt delivery, timing or storage durability.
