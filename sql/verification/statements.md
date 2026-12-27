# Statement and result contracts

[statements.rs](statements.rs) gives a Verus contract for each supported
application export in the [inventory](../../docs/testing/turso-sql/c-api-audience.tsv)
under **Statements and parameters** (39) and **Rows and metadata** (23).
The inventory excludes `sqlite3_transfer_bindings` from support. Run
`verus --crate-type=lib sql/verification/statements.rs` at the repository root
with the project's Verus toolchain.

A Boolean relation constrains the supplied input, result code, outputs and
post-state. A getter returns an observation. A struct update preserves the
omitted fields. An absent statement denotes a null handle. An absent text
denotes a null pointer, while an empty byte sequence is present. Theorems
reason about serialized calls at API boundaries. They do not certify the
unsafe C binding or derive VM events from a SQL query.

## Domain and inputs

* Use a live application-owned statement satisfying `valid` on its owning
  connection, except where the signature models a null handle. Pass fresh
  allocation identities and the actual connection's current statement list
  in enumeration order. Never use a finalized pointer again. An explicit
  `recommends` marks an observation's domain. Mathematical values outside
  the domain carry no guarantee.
* Pass well-formed C arguments, readable input ranges, correctly typed output
  storage and counts representable by their ABI types. Byte sequences omit
  output terminators. Supply the actual first input terminator offset, measured
  in bytes even for UTF-16. An explicitly bounded unterminated input can use
  the buffer length as the offset. The lexer skips comments and whitespace,
  classifies quoted text as a single token and reports incomplete tokens.
  Completion checks statement endings, including the trigger terminator.
* The compiler supplies the first statement, its tail offset, flags-dependent
  compilation result, slot names with holes and plan metadata. SQL expansion,
  schema resolution, numeric parsing, floating-point formatting and character
  conversion are functions supplied at the boundary. These functions must
  implement the chosen SQLite profile. UTF-16 decoding handles byte order
  marks. Real values use IEEE 754 bits after normalizing NaN to SQL NULL.
  Parameter indexes start at one. Result columns start at zero.
* Bindings carry a logical value and an ownership obligation. A static buffer
  must stay valid while referenced. A custom destructor gets a fresh token
  for each call. The release sequence records detached obligations. Destructor
  reentry on other statements belongs to the caller. Allocation flags denote
  actual failures at the indicated operation. A failed UTF-16 conversion after
  installation leaves the logical value and owner in place. The VM or SQL
  expander supplies the outcome of a later materialization attempt.
* A VM outcome belongs to this plan, binding vector and execution position.
  The VM supplies restart after an ordinary terminal result and continuation
  after lock contention. It supplies schema expiration, successful recompile
  metadata or the failure that prevented execution. Callback failures can
  carry a busy code without representing a retryable lock wait. A cleanup
  failure overrides the saved result. The connection's current extended-code
  setting controls the public reset or finalize result.
* Column getters observe the original row before conversions. Pointer tokens
  use separate row and plan generations. The adapter advances the per-column
  format generation upon a pointer-invalidating conversion. Use a token only
  for a successful non-null observation. Bytes and metadata describe logical
  contents. Native alignment, actual addresses and allocation races require
  implementation checks.
* A batch supplies the ordered textual callback frames up to the first engine
  error, with ordinary empty-result behavior and C string truncation. The
  indexed callback supplies the return code at each invocation. Table
  allocation tracks distinct live arrays. Error message bytes, callback side
  effects, subsequent SQL after an abort and allocator layout are outside
  this model.

The `sqlite3_get_table` target preserves a null pointer for SQL NULL.
The current frontend instead copies the text `"NULL"`. The
[C probe](../../docs/testing/turso-sql/formal.md#two-observed-implementation-differences)
exhibits this difference, and `null_cell_witness` constructs the intended
two-column result in [api.rs](api.rs).

## Verified properties and implementation evidence

The proofs cover ready-state initialization, parameter lookup uniqueness,
single-slot replacement, ownership on failure and release after clearing.
They connect step results to row availability, preserve bindings through
reset, recover legacy diagnostics, invalidate previous-row borrows and retain
metadata through reset. Further proofs check callback termination at the
first rejection and show that freeing a returned table restores the caller's
allocation map. The lifecycle and batch witnesses construct successful traces
without requiring the transitions as hypotheses.

Implementation checks remain necessary for the imported observations and the
mapping from C states. See the differential histories for
[statement cleanup](../../docs/testing/turso-sql/c-api-cleanup.md),
[step retry](../../docs/testing/turso-sql/c-api-step-errors.md),
[legacy preparation](../../docs/testing/turso-sql/legacy-prepare.md),
[EXPLAIN](../../docs/testing/turso-sql/stmt-explain.md),
[UTF-16 ownership](../../docs/testing/turso-sql/text64.md) and
[column metadata](../../docs/testing/turso-sql/column-metadata.md).
