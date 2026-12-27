# Mako C adapter contracts

[mako.rs](mako.rs) specifies the 14 public `mako_sql_*` functions in
[mako_sql.h](../mako-sql-capi/include/mako_sql.h).
[verified.rs](../mako-sql-capi/src/verified.rs) is compiled by both the
production binding and the Verus verifier. The implementation uses the
same executable decisions that the verifier checks.

## State and ownership

An opaque handle is a fresh allocation token. The native pointer may reuse a
previous address. The model uses increasing tokens to distinguish lifetimes.
All live allocations precede `State.next`. Client calls require live handles
of the correct type, unless a parameter permits NULL. Strings are borrowed
through their first NUL. An input namespace must cover 16 readable bytes.
A writable output is aligned, sized for its type and disjoint from other live
objects and outputs. Callers must free an old diagnostic before reusing its
slot. Destruction requires exclusive access and happens once per allocation.
The model serializes database and registry events at their observation points.
A concurrent open can retain a snapshot captured before unregister.

`Reply.post` describes the resulting owner state. `handle` is a new runtime
or registration when creation succeeds. `error` is the final diagnostic
output if requested, including an owned error returned on a successful lookup.
Absent values at writable pointer outputs mean NULL. The special scalar
outputs for transaction identity and resolution use `None` to mean no write.
Runtime and catalog entry points require the native build.
The parser, node startup, readiness wait and catalog initializer supply their
own results. Successful startup supplies the set of SQL-owned table IDs.
Provider failures supply nonzero SQLite codes, storage kinds and messages.
The model uses an empty message as a placeholder for locally generated error
wording. The message encoding proof covers arbitrary input bytes.

A runtime token identifies its backend for as long as a catalog, open handle
or diagnostic retains a strong reference. Closing the public runtime handle
removes only its direct owner. Registry membership is determined by the
exact byte name and current registration owner. Persistent opens include
decoded URI names. Private memory and temporary opens use local storage.
Registration excludes the empty name, `:memory:` and the `file:` prefix.
Configuring an attachment requires UTF-8, the same backend and an unused name
or the same target. Existing connection snapshots are preserved. Catalog
initialization passes the exact table and namespace to its provider. A failed
initialization retains that backend for outcome resolution.

## Executable boundaries

| Adapter | Directly checked decisions |
| --- | --- |
| [runtime.rs](../mako-sql-capi/src/runtime.rs) | `ffi::finish` uses `complete` to transfer the success resource or optional error and preserve the result code. |
| [registry.rs](../mako-sql-capi/src/registry.rs) | `reserved` checks the exact name bytes. `take_slot` transfers the current thread's diagnostic once. `original` preserves the failed open's original identity and backend. |
| [ffi.rs](../mako-sql-capi/src/ffi.rs) | `escape` preserves nonzero bytes and replaces each NUL with the two bytes for `\0`. `primary` maps the public storage kind to its SQLite code. `take_slot` also handles optional identity and diagnostic copies. `identity` preserves all four integer fields. |
| [ffi.rs](../mako-sql-capi/src/ffi.rs) resolution | `original` admits only UNKNOWN_COMMIT with both identity and backend. `outcome` encodes Commit as 1 and Abort as 2. `complete` yields no scalar value on failure. |

`mako_sql_last_open_error` consumes the calling thread's slot only with a
valid output. `mako_sql_storage_error` copies the diagnostic from an existing
handle, including a failed-open handle. Each copy owns an independent message
and retains the original authority. A message borrow expires on freeing its
error. A null error returns the static empty message, storage kind zero and
no transaction identity. The resolver queries the original backend and ID.
COMMITTED_FAILURE already identifies a commit and cannot be resolved as
uncertain. No resolution path executes SQL or revives a failed connection.

The harnesses in [mako.rs](mako.rs) compose the executable decisions with
observations of abstract diagnostics. The model separately proves properties
of registry replacement, initialization, readiness, thread isolation,
independent copies, exact authority after close and failure preservation.
The [adapter tests](../mako-sql-capi/tests/support/diagnostics.rs) exercise
the C calls with all storage kinds, wide identity fields, null output slots,
embedded NUL, a failed resolution followed by Abort and backend release.
The [registry tests](../mako-sql-capi/src/registry.rs) cover failed opens,
retention, prepare failure and Commit.

## Registry mutation

The implementation uses a single existing registry lock. `claim` gets the
previous binding, rejects a live duplicate and otherwise inserts the weak
reference derived from the supplied owner. `withdraw` checks that the
binding at the exact key belongs to the supplied owner before removing it.
Both functions prove the effect on the entire map. `replace_binding`
publishes a validated attachment by replacing the owner's strong pointer
and the corresponding registry weak pointer while the lock is held. A
mismatch leaves both slots unchanged. The binding's private caller checks
the expected invariant that a live registration owns its slot. Previously
opened connections retain their own catalog configurations.

These proofs use the Verus standard library's ordered-map contracts. The
generic key must obey its total ordering law. For production, exact
lexicographic ordering of byte vectors is a standard library dependency.
Callback postconditions specify when a weak upgrade succeeds, whether
a binding belongs to the expected owner and how a weak pointer is derived.
The verifier checks the effect of the actual callback result at each call.
`registry_history` and `switch_binding` instantiate all these operations
with numeric keys and explicit allocation tokens. They exercise expiration,
duplicate refusal, stale-owner refusal, valid removal and replacement.
The registry tests repeat these paths with byte keys and real `Arc` and
`Weak` values, including cross-runtime refusal and self-attachment.

`authorized_table` checks membership in the native runtime's set of
SQL-owned table IDs. `access` gives a read-only request precedence over
a URI restriction on the main catalog. Parsing the flags, assembling the
authorized set and validating a proposed attachment through
`Database::with_catalog` remain adapter obligations.

## Remaining trust

Verus does not check raw C pointer provenance, ABI layout, allocator success,
`Arc` reference counting, lock acquisition, TLS isolation, provider
installation, decoding, runtime configuration or database I/O here. Adapter
code maps external Rust enums to the public storage kinds and the backend
outcome to a Boolean. It supplies identities and backend borrows from the
same diagnostic, performs the actual pointer writes and invokes drops.
Tests cover these connections. The model takes backend responses as inputs
and assumes that a successful resolution for a particular backend and
transaction reports its durable decision. This is a separate obligation from
proving the binding selects the original request and never initiates a retry.
