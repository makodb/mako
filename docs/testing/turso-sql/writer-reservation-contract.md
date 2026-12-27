# Bounded writer reservation contract

The shared STO protocol now has a bounded registry for writer claims over a
physical table and an opaque byte prefix. Shared claims allow ordinary writers
to coexist. A Reserved claim conflicts with every foreign writer whose prefix
overlaps it. An empty prefix covers the whole table. The core has no SQL key
encoding or dependency on Turso, storage engines, routing or RPC.

Claims bind the original transaction, participant lease, term, physical owner
and registry incarnation. Repeated admission cannot downgrade Reserved to
Shared. Contention and capacity are successful typed results, so an adapter can
retract partial acquisition while keeping the caller's original reader alive.
The registry holds at most 4,096 claims; prefixes obey the existing 1,024-byte
key limit. Removed serials are never reused in an incarnation.

Expired claims still conflict until the participant has been cancelled and
fenced. Prepare freezes lifetime. An uncertain prepare or installation also
freezes lifetime. Neither can be removed by the ordinary expiry or partial
admission cancellation path. Physical completion must be confirmed before a
terminal releases the claim.

Recovery starts with admission closed. It restores frozen claims and rejects
conflicting claims, changed origin or mode, invalid identities and capacity
overflow. A failed restore keeps recovery failed. A new registry incarnation
prevents old handles from releasing recovered claims.

These are protocol rules, not distributed admission yet. The runtime must still
establish the supplied authority, cancellation and physical-completion facts.
It must acquire every required owner's claim before exposing writer admission,
persist claims with prepare, restore them before serving requests, and enforce
the declared key scope. SQL transaction modes remain unsupported at this point.

## Qualification

The initial prefix stub failed the overlap test. The implementation passes three
decision tests and nine registry histories. They cover binary prefixes, shared
writers, reserved upgrades, stale identities, expiry, unknown completion,
recovery, capacity, partial acquisition and partial physical completion across
two modeled owners. The modeled owners have distinct owner/incarnation pairs.

Verus verifies 15 new obligations. Seven semantic negative controls reject
different-byte overlap, refusal of equal prefixes, competing reserved writers,
silent downgrade, prepared/uncertain expiry, unknown completion release and
prepared cancellation. The adapter correspondence audit now includes the
registry's calls into the verified core and its identity/recovery checks.

The full bounded upper gate passed 101 stages in 233.430 seconds under its
unchanged 300-second limit. It ran 216 protocol scenarios, 48 workspace tests,
30 sharding tests, the production proofs and their negative controls. The STO
decision proof reports 77 verified and zero errors. All 335 recorded source
inputs still matched after the run. Strict core Clippy, formatting of the new
ordinary Rust files and the Git whitespace check passed.

The first full-gate attempt stopped at the module inventory audit. The new
registry had not been added to that explicit inventory. After adding it, the
second run passed. The failed run and the initial negative test remain in the
artifact ledger; no test, proof or time limit was weakened.

The report is `mako-upper/upper/runs/20261129T160728-xef5j0s_/report.json`, relative
to `/var/tmp/mako-turso-sql-build`. Logs and report files are hashed in
[writer-reservation-contract-logs.sha256](writer-reservation-contract-logs.sha256).
Qualification used base commit `0bbfa9dc5ad8dbf546b44b97f7f9fa9bc4acc4e9` plus
the source hashes in the report. Mainline was fetched and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container:

```sh
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_write_reservation --test protocol_writer_claims
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --lib --test protocol_writer_claims --test protocol_write_reservation --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper CARGO_BUILD_JOBS=8 bash ci/upper.sh --cpus 8
```

Next, persist writer scope and mode in the participant journal, preserving
existing record and checkpoint encodings. Then bind the registry to native
participant admission, heartbeat, prepare, recovery and physical completion.
Native histories must qualify that binding before enabling BEGIN IMMEDIATE.
