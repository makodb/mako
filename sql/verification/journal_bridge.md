# Executable private-write journal

The [staged session](../../crates/mako-kv/src/staged.rs) and the Verus target
compile the same [journal implementation](../../crates/mako-kv/src/staged/verified.rs).
[The SQL bridge](journal_bridge.rs) relates its postconditions to the
[independent journal model](staging.rs) and [SQL transaction model](transaction.rs).

## Properties checked on executable code

* `budget` decides admission against key, undo-entry and byte limits. It counts
  inherited alias keys and bytes, charges 128 bytes plus the key and payload,
  and records absence as a distinct undo entry. A tombstone has no payload
  and occupies a live slot. Calculations widen to 128 bits, then narrow after
  the bounds check. Total live and logged charges remain separate.
* `install` inserts into the actual ordered map and moves the displaced value
  into the log whenever a savepoint is active. The entry distinguishes an
  absent key, a staged tombstone and a staged value. The wrapper clones one
  key only when the log needs it.
* `save` checks depth and allocates a strictly increasing transaction-local
  sequence number. Each mark snapshots the log position and both charges.
  Marks can have identical offsets. `finish_mark` checks ownership and active
  sequence, then invokes rollback or release. An inactive mark or exhausted
  rollback generation leaves the map, stack, counters and log unchanged.
* `rollback` pops displaced effects in reverse order. The loop invariant
  preserves the result of rewinding to the requested offset throughout the
  loop. On completion the target remains active, younger marks disappear and
  charges revert to the saved pair. `release` removes the target and younger
  marks without changing the map or generation. Releasing the outermost mark
  drops the entire log and resets its byte charge.
* `advance` increments exactly once or reports exhaustion without wrapping.
  `poison` keeps the first provider failure. `healthy` returns that error on
  every later check. The SQL refusal harness connects a rejected write to
  cursor invalidation and an optional subsequent poison transition.

## Ordinary commit and rollback

`StagedSession::commit` and `rollback` call `complete` in the shared module.
Verus checks its provider call sequence and returned error against
`completed`. Every entry below records the actual reply, including error
payloads. A flush represents a single pass over the staged effects.

| Request and replies | Provider calls in order | Returned result |
| --- | --- | --- |
| Explicit rollback | Rollback | Rollback result |
| Validation failed, including poison | Validate, rollback | Cleanup error if any, otherwise validation error |
| Validation passed and flush failed | Validate, flush, rollback | Cleanup error if any, otherwise flush error |
| Validation and flush passed | Validate, flush, commit | Commit result |

All errors carry the supplied attempt identity. A terminal failure ends
the trace even when the reply is uncertain. `terminal_error` proves that
such an error is last and preserves its payload and ID. `ordinary_trace`
calls the algorithm with a verified provider for arbitrary replies. Checks
that replace a cleanup error with the earlier failure, roll back a successful
flush or submit commit twice each fail verification.

The provider contract requires that every operation append its actual reply
to its own initially empty ghost trace. Validation includes the poison gate
and inherited reader checks. The Rust trait adapter must implement those
checks faithfully, flush precisely the surviving changes and delegate to
the original attempt once per call. It takes the inner session on either
terminal call, preventing a second rollback in Drop. It must supply the
original ID and attach the returned ID to the concrete error. Tests exercise
these adapter obligations for poisoned sessions, partial flush failure,
commit conflict and lost terminal replies. The proof concerns ordinary
completion. Retained readers, panic unwinding, provider internals and
resolution of an uncertain distributed outcome have separate obligations.

## Correspondence and limits

The ghost history holds one map at each log position. `write_records_history`
checks preservation on insertion, including the case where no marks exist.
`same_rewind` equates the shrinking-vector loop contract with a fixed-log
recursion for every prefix and stopping position. `matches_tx` ties every
mark to its SQL token and saved overlay, plus the current map to the current
SQL overlay. `create_savepoint` and `finish_savepoint` establish this relation
again on the resulting stack. For rollback and release the resulting overlay
answers an arbitrary SQL key according to the resulting logical image.

The ordered-map proof is generic in the key and value. It uses Verus's
standard library contract for a key obeying the comparison laws. The adapter
must supply the transaction equality check, an order and cloning operation
that preserve key identity, correct measured lengths and inherited charges,
and the admitted cost for this exact mutation. It must call the gate before
operations and keep provider failures distinct from ordinary refusals. The
proof does not establish these obligations for the concrete alias and byte
key, verify the Rust wrapper's dispatch, or decode SQL trees from bytes.
The correspondence takes a correctly decoded history and SQL overlay as
inputs. Backend ordering, crash recovery and terminal retained-view handling
still require their own checks.

## Reproduction

Run the [SQL verification target](README.md) for the bridge. An independent
check of the production module and its integration tests uses the following
commands from the repository root.

```sh
verus --crate-type=lib crates/mako-kv/src/staged/verified.rs
cargo test --locked --manifest-path crates/Cargo.toml -p mako-kv --test staged
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv --lib --test staged --no-deps -- -D warnings
```

The executable trace calls the production functions on an ordered map with
integer keys. It checks restoration of both absence and a tombstone. The
[staged tests](../../crates/mako-kv/tests/staged.rs) exercise equal-offset
marks, replacement at the exact byte limit, outer release, stale handles and
histories compared against full snapshots. Mutation checks can drop the
target on rollback, omit removal of a previously absent key or overwrite the
first poisoned diagnostic. Each change violates a production proof.
