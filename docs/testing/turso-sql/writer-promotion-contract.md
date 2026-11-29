# Reversible writer promotion

SQLite permits BEGIN IMMEDIATE over an existing writer. With concurrent ordinary
Mako writers, acquiring the stronger reservation can succeed on one participant
and fail on another. Initial-admission cancellation would release the original
Shared claim and lose the protection needed by that writer's private effects.

The bounded registry now supports a separate promotion operation. A successful
promotion keeps the same origin and scope, replaces its claim ID with a fresh
serial and provisionally holds Reserved ownership. It consumes no extra capacity
slot. The caller must confirm every participant before exposing success. A typed
acquisition refusal requires reverting every provisional success to Shared,
without releasing the claim. Confirmation and reversal are individually
idempotent; each rejects the other's completed outcome.

A later promotion allocates another serial. Delayed confirmation or reversal
cannot target it, even while it is provisional. Prepared, uncertain, expired or
unhealthy ownership cannot promote, confirm or revert. Provisional claims cannot
prepare, use initial-admission cancellation or restore as final durable metadata.
Unknown operations keep their existing physical-completion and fencing rules.
The existing direct local acquire operation still upgrades atomically; it
invalidates any reversal token from an earlier reverted promotion.

These are registry and verified decision changes. The native public API still
refuses promotion, and the SQL frontend still rejects BEGIN IMMEDIATE. No wire or
journal encoding changes in this checkpoint. The native binding must update its
held ID before replying, preserve private effects on confirmed reversal and
poison the original attempt on unknown acquisition, reversal or confirmation.

## Qualification

The initial two-owner history failed with the unsupported promotion stub, then
passed with the registry implementation. Eight new registry histories cover
partial refusal, stale tokens before and after confirmation, full capacity,
exact scopes and origins, expiry, recovery and the legacy local acquire path.
An exhaustive decision case covers all modes, promotion states, lease phases,
identity mismatches, health values and deadline boundaries.

The complete upper gate passed 106 stages in 241.618 seconds under its unchanged
300-second limit. It ran 239 protocol scenarios, 56 workspace tests and 30
sharding tests, with 82 STO decisions verified and zero errors. The three added
negative controls were rejected for permitting reversal after confirmation,
preparing provisional ownership and promoting expired or frozen ownership.
Strict Clippy and affected-file formatting passed. The first Clippy invocation
requested `matches!` instead of a boolean match; its failure log is retained.

All six existing native writer-claim histories passed in fresh processes,
including the real 35-second renewal history. They check the existing native
path, which does not yet call promotion. The preceding
[scoped KV checkpoint](kv-scopes.md) records the full KV, SQL, Rocks and CLI
regressions; the native promotion binding will qualify those paths again.

All 439 frozen inputs and 342 upper inputs matched after qualification. The upper
report is `mako-upper/upper/runs/20261129T185843-hbafrlmy/report.json`, relative to
`/var/tmp/mako-turso-sql-build`. Logs and source manifests are hashed in
[writer-promotion-contract-logs.sha256](writer-promotion-contract-logs.sha256).
The qualification base is `829938eb6ea658d72cc1be44d4fe4f5339588787` plus those
hashes. Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-upper/upper/target CARGO_BUILD_JOBS=8
cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_writer_promotions --test protocol_write_reservation --test protocol_writer_claims
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_writer_promotions --test protocol_write_reservation --test protocol_writer_claims --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
CARGO_TARGET_DIR=/build/mako-target python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --test writer_claims
```

Next, append native promotion, confirmation and reversal requests. Reject mutation
and prepare while promotion is provisional, keep participant leases renewed and
retain the elapsed-time admission check. Exercise partial acquisition, lost
responses, original private writes, exact-ID cleanup and recovery before enabling
promotion through the shared KV interface and Turso.
