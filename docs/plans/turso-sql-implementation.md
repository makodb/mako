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
