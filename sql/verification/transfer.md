# Incremental BLOB and transfer contracts

[transfer.rs](transfer.rs) models the 13 supported functions in the BLOBs
and data transfer group of the [audience inventory](../../docs/testing/turso-sql/c-api-audience.tsv).
All return codes are primary codes. Names, transaction status and storage
results are inputs from the adapter. Relations reject use after close and
out-of-domain buffers. The caller supplies valid pointers and sizes
representable by the C ABI. The proofs concern observable transitions on
one selected handle or schema. Raw pointer safety, diagnostics outside the
listed observations, and implementation refinement need separate evidence.

## Incremental BLOB handles

A lookup resolves a row and column in a transaction and carries the flags
that govern writable access. Each live handle tracks the current byte value,
including raw TEXT. Successful writes preserve its size and every byte
outside the requested range. Read-your-write holds until the next change.
The adapter must synchronize other BLOB writers' updates into this value.
An ordinary SQL update to any column in the row, or a deletion, invalidates
the pin even if the bytes stay equal. A subsequent in-range read, including
a zero-byte read, detects expiry. The reported size then becomes zero.
Reopen retains the table, column, transaction and access rights. A failed
reopen prevents later reuse.

Data rollback revokes a writer and preserves its reported size. That writer's
close returns ABORT and cannot commit a successor. At close, `owns_writer`
means the statement still holds the current writer transaction. The last
owner in autocommit can commit, roll back on error or lose the commit reply.
Every outcome consumes the handle. The model isolates the immediate byte
operation from the durability of the enclosing transaction. See the
[BLOB cases](../../docs/testing/turso-sql/blob-raw-text.md).

## Online backup

A live backup reserves its selected destination and retains the source.
A deferred BEGIN alone does not count as an active destination transaction.
Page units describe the logical source, independent of physical root numbers
and header materialization for an empty destination. Counters reflect the
last sampled view. A nonnegative budget bounds new progress. A negative
budget requests all remaining pages. The adapter must classify source
changes against the certified source view. For purely local changes,
refresh the prefix before advancing. For external or mixed changes,
restart even when the source size is unchanged.

Only a complete staged image may be published. An ordinary failure event
records no additional progress. BUSY and LOCKED permit retries. Immediate
finish reports the retained status, as in the pinned implementation.
Finishing early discards the staged prefix. A lost commit reply records
IOERR and retains a transaction ID. The destination becomes unknown to the
handle. Repeating step or calling finish cannot retry the commit or conclude
that rollback occurred. Recovery resolves that ID separately. The proof
example completes a backup after a BUSY retry. The
[adapter cases](../mako-sql-capi/tests/support/backup_model.rs) exercise
source classification, cancellation and lost replies.

## Database images

The selected connection view includes private writes. Its serialized bytes
are an input to the model. Ordinary successful nonempty output is detached
and caller-owned. NOCOPY reports the size even when no contiguous backing
exists. Its read-only borrow ends on a write attempt, replacement or close.
An unresolved schema returns NULL and size −1. The size observation is
ignored when the caller supplies no output pointer.

Deserialize uses the first N bytes of a buffer of capacity M. Malformed
image errors may surface on later SQL access. TEMP or an unknown schema
returns ERROR. Readers and backups block replacement. FREEONCLOSE transfers
a SQLite allocation on success and releases it immediately on failure.
Otherwise the application keeps the buffer stable and unmodified while
borrowed. RESIZEABLE requires ownership transfer. A fixed buffer cannot grow
past M, and READONLY forbids writes. Verus proves rollback on failure, byte
round trips, borrow revocation, and isolation from the shared image.
SQLite page decoding, transaction admission, mixed durable commits and
physical allocation are outside the image relation. See
[serialization](../../docs/testing/turso-sql/serialization.md) and
[deserialization](../../docs/testing/turso-sql/deserialization.md).
