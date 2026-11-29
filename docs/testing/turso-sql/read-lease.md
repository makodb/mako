# Leases for completed read views

`sto-core::protocol::read_lease` holds a bounded set of immutable payloads after
their original transaction lane can be reused. Each handle identifies a physical
owner, a server incarnation and a monotonically allocated serial. Serials are
never recycled within an incarnation. A restart must supply a fresh incarnation.

An entry records the exact originating transaction, participant lease and term.
It begins pending. Only confirmed completion of that origin can make it readable;
confirmation must cover physical cleanup or installation and the required outcome
authority. Repeating the same decision is harmless, while a conflicting decision
is refused. The registry never decides a transaction or replaces its payload.

Renewal requires a live handle and healthy authority. It cannot shorten a lease,
revive an expired entry or change a confirmed outcome. Neither reads nor completion
implicitly renew a lease. Sweeps drop expired ownership, and close is idempotent
for a missing serial in the same incarnation. Old requests cannot reach a
successor entry. Time must be monotone; tick/deadline and serial exhaustion refuse
admission without wrapping.

The registry permits at most 128 entries. Its payload will contain both the
physical snapshot and the original routing/epoch protection. A read that clones
that payload keeps its protection until the operation finishes, even if expiry
or close removes the registry entry concurrently. This lifetime rule does not
authorize serving data after authority has failed.

## Qualification

Six histories cover exact-origin completion, uncertain and contradictory outcomes,
expiry and renewal, owner/incarnation/serial mismatch, delayed operations after
close or replacement, bounded capacity, clock and serial exhaustion, and an
in-flight reader retaining ownership after expiry. The production registry calls
the decisions in `verified/read_lease.rs`.

The fixed source passed all 88 upper stages in 221.594 seconds under the
unchanged 300-second deadline. This includes 196 distributed STO, 36 workspace
and 30 sharding tests, 61 production protocol proof obligations, all nine new
semantic negative controls and every prior control. Strict protocol-library
Clippy and registry formatting passed. The gate's scenario and proof minimums
increase from 190 to 196 and from 53 to 61 respectively.

The first direct proof identified an opaque derived equality in the executable
terminal guard. The implementation now matches each identical enum pair
explicitly; the specified outcome condition was unchanged. That failed proof
and the initial syntax failure are retained with the passing results.

Commands used the Rust 1.97.1 container:

```sh
export CARGO_TARGET_DIR=/build/mako-upper/upper/target CARGO_BUILD_JOBS=8
cargo test --locked --manifest-path crates/Cargo.toml -p sto-core \
  --features protocol --lib protocol::read_lease
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-core \
  --features protocol --lib --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Logs remain under `/var/tmp/mako-turso-sql-build`; relative paths and hashes are
in [read-lease-logs.sha256](read-lease-logs.sha256). The upper report is
`mako-upper/upper/runs/20261129T103613-1nl646qk/report.json`. No existing native
runtime path calls this new registry yet. Native storage and SQL suites were
unchanged and were not rerun for this contract checkpoint.

This is the storage-independent lease contract. Shard RPC dispatch, renewal,
idle cleanup and client ownership are not wired to it yet; it does not qualify
distributed reads after commit.

## Runtime integration next

1. Share the original `Protection` through reference-counted ownership. Cloning
   must retain the same pin, permit and captured routing view, without fresh
   admission. Completion and quarantined recovery must release only their own
   references.
2. Export through an active participant request before physical writes are
   staged. Cache the exported ID in that exact attempt so expiry or a lost reply
   cannot cause silent recapture. Register the physical view and shared protection
   as one payload. Preserve existing wire discriminants when appending messages.
3. Confirm only after known participant completion. Permit separate read,
   bounded scan, renewal and close requests after the original lane is reused.
   Validate the full handle, owner, original authority and route; do not redirect
   an old handle to a new leader. Run expiry from the owned shard service even
   when no requests arrive.
4. Export all participants before a retained commit, then expose the assembled
   client view only after every terminal acknowledgement. Preserve identity on
   unknown commit. A known commit followed by loss of a read handle must be
   reported as committed with a read failure, never as retryable abort.
5. `StagedSession` can export immediately before flushing its private writes;
   the physical participants are still unmodified at that point. After known
   commit, overlay those own effects on the original base. Renewal must cover
   busy scans as well as idle cursors; closing the last reader releases leases.

Later write upgrades need a separate proof that a fresh execution view equals
the retained base plus this connection's known committed effects. Simply expecting
the generation to equal the old generation plus one is unsafe: the Rocks
materializer may publish several transactions in one native batch and advance
its data generation once. Such a test could hide another transaction's changes.
Do not recapture blindly, replay SQL, or serialize all ordinary writers to bypass
this requirement. Keep this part of phase 2d open until its storage evidence and
SQLite histories are implemented.
