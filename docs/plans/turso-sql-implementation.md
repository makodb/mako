# Production verification of the Mako SQL adapter

This work follows the [SQLite contract milestone](../../sql/verification/README.md).
The application surface stays at 135 exported SQLite functions with the
[agreed exclusions](../testing/turso-sql/c-api-symbols.md#unsupported-application-functions).
The 14 functions in [mako_sql.h](../../sql/mako-sql-capi/include/mako_sql.h)
are a second, Mako-specific surface.

## Milestones

| Step | Work | Exit check |
| --- | --- | --- |
| 1 | Specify the 14 native runtime, catalog, diagnostic and resolution calls | Match declarations, definitions and named contracts. Exercise live and failed handles, output initialization, unregister, close and recovery. |
| 2 | Verify staged KV and savepoint operations | Cargo runs the verified functions. Check nested marks, rollback and release, earlier values and tombstones, resource or generation refusal, and read visibility. |
| 3 | Verify table, index and catalog operations | Check production ordering, edits and catalog state changes against logical invariants. Exercise atomic failure paths and storage histories. |
| 4 | Connect the Turso execution boundary to Mako | Check executable decisions for range isolation, session ownership, savepoints, statement cleanup and transaction outcomes. Check matching model obligations and mixed operations on the real adapter. |
| 5 | Verify handle ownership and error propagation | Check lifetime and resolution decisions at the native C boundary. Preserve transaction identity and distinguish definite, uncertain and committed failures. Check C and Rust callers. |
| 6 | Integrate and qualify | Verify the composition, check production source inclusion and per-function results, reject semantic regressions, run mock, storage and native checks, record trust boundaries and merge any mainline changes. |

Work on disjoint modules can proceed concurrently. Each milestone must identify
the actual executable Rust that Cargo and Verus share. A parallel mathematical
model or matching function name alone cannot discharge an implementation
obligation. Test the surrounding adapter and report any remaining obligations
explicitly, including memory safety, codec assumptions and backend callbacks.
Use fresh proof inputs, the pinned verifier and the existing container. Check
mainline at stable checkpoints. Keep changes on `feature/turso-sql`.

## Implementation record

The six milestone checks are implemented on `feature/turso-sql`. The
[verification record](../testing/turso-sql/formal.md) lists commands,
regression controls and native evidence. Each result below applies to the
stated operations under the provider contracts described in the linked notes.

| Step | Result | Evidence |
| --- | --- | --- |
| 1 | All 14 names match the public header, exported definitions and formal contracts. | [Mako contracts](../../sql/verification/mako.md) |
| 2 | The production map, undo log, limits, marks and ordinary completion dispatch share executable bodies with Verus. | [Journal](../../sql/verification/journal_bridge.md) |
| 3 | Node search, edits, balancing, catalog keys, root allocation and atomic cleanup have executable proofs. | [Tree refinement](../../sql/verification/tree_bridge.md) |
| 4 | The logical session uses the checked scan endpoint, savepoint transfer, writer dispatch and publication decisions. | [Session refinement](../../sql/verification/session_bridge.md) |
| 5 | Checked registry transitions retain the owning identity. Resolution accepts an original uncertain attempt and refuses a known commit. | [Registry and C diagnostics](../../sql/verification/mako.md#registry-mutation) |
| 6 | The full proof, mutation suite, KV, storage, mock, focused native tests and standalone C consumer pass on the recorded inputs. | [Qualification](../testing/turso-sql/formal.md#recorded-checks) |

The proof boundary ends at the contracts for callbacks, native storage,
reference counting and decoding. Whole-program verification of the Rust
wrappers, raw C pointer safety, all recursive disk-tree traversals and the
Turso VM remains open. The SQL compatibility and recovery campaign in the
[main plan](turso-sql.md) continues independently.
